//! Last-resort translation of content no route in the chain can read.
//!
//! The chain is tried first and in full. Only when every route that answered
//! has refused the attachments does the gateway ask a model that *can* read
//! them to describe them, substitute the description as text, and retry. The
//! request then succeeds on a route that could never have succeeded as sent.
//!
//! Two things this is careful not to become:
//!
//! - **A silent wrong answer.** The substituted text says, in the transcript
//!   the model reads, that it is a description produced by another model and
//!   not the original content. A model asked "what colour is this" answers from
//!   a description and says so, rather than inventing a perception it never had.
//!   That is the difference between this and dropping the part, which would be
//!   the worst failure class in docs/gateway-reliability-invariant.md.
//! - **The expensive part of an outage.** Every call is bounded by cost, rate
//!   and concurrency, and descriptions are cached by content hash so a session
//!   that resends one screenshot every turn pays for it once. When a bound is
//!   hit the gateway declines to bridge and returns the honest refusal.

use crate::*;

mod budget;
mod cache;
mod describe;

/// What one bridge pass did, for the log and the client-visible notice.
pub(crate) struct Bridged {
    pub(crate) parts: u64,
    pub(crate) kinds: BTreeSet<Modality>,
    pub(crate) describer: String,
}

impl Bridged {
    pub(crate) fn notice(&self) -> String {
        format!(
            "parts={};kinds={};describer={}",
            self.parts,
            self.kinds
                .iter()
                .map(|kind| kind.label())
                .collect::<Vec<_>>()
                .join(","),
            self.describer
        )
    }
}

fn marker(modality: Modality, describer: &str, description: &str) -> String {
    format!(
        "[Mantice: this {} was not readable by the answering model. {describer} described it as \
follows. The description is second-hand evidence, not the original content; say so if the \
answer depends on detail it may have missed.]\n{description}",
        modality.label()
    )
}

/// Replace every non-text part with a description, in place.
///
/// `None` when nothing could be bridged, which leaves `body` untouched so the
/// caller can return the ordinary refusal. Parts that cannot be described are
/// left alone rather than dropped: losing content silently is the one outcome
/// worse than refusing.
pub(crate) fn substitute(
    state: &AppState,
    body: &mut Option<Json>,
    exhausted_model: &str,
) -> Option<Bridged> {
    let body = body.as_mut()?;
    let modalities = request_modalities(body);
    if modalities.is_empty() {
        return None;
    }
    let groups = models_reading(state, None, exhausted_model, &modalities);
    let mut parts = 0_u64;
    let mut kinds = BTreeSet::new();
    let mut describer = String::new();
    each_part_mut(body, |part| {
        let Some(modality) = part_modality(part) else {
            return;
        };
        let Some(payload) = nested_url(part).map(str::to_string) else {
            return;
        };
        let key = cache::key(modality, &payload);
        let described = cache::lookup(&key).or_else(|| {
            groups
                .iter()
                .find_map(|group| describe::once(state, group, part))
                .inspect(|(model, text)| cache::remember(key.clone(), model.clone(), text.clone()))
        });
        let Some((model, text)) = described else {
            return;
        };
        describer = model;
        *part = object([
            ("type", Json::string("text")),
            ("text", Json::string(marker(modality, &describer, &text))),
        ]);
        parts += 1;
        kinds.insert(modality);
    });
    (parts > 0).then_some(Bridged {
        parts,
        kinds,
        describer,
    })
}

/// A bridged answer is still an answer about content the model never perceived,
/// so it must not leave silently. The transcript marker tells the model; this
/// tells the client's machinery.
///
/// Request-scoped by construction: one worker thread owns a request from
/// admission to response, and the stored id is checked on the way out, so a
/// notice can never attach itself to a different request's response.
mod notice {
    use std::cell::RefCell;

    thread_local! {
        static NOTICE: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
    }

    pub(crate) fn record(request_id: &str, notice: String) {
        NOTICE.with_borrow_mut(|slot| *slot = Some((request_id.to_string(), notice)));
    }

    pub(crate) fn take(request_id: &str) -> Option<String> {
        NOTICE.with_borrow_mut(|slot| match slot {
            Some((owner, _)) if owner == request_id => slot.take().map(|(_, notice)| notice),
            _ => None,
        })
    }
}

pub(crate) use notice::{record as record_notice, take as take_notice};

/// Stamp `X-Mantice-Modality-Bridged` on a response whose request was bridged.
pub(crate) fn declare(request_id: &str, response: &mut HttpResponse) {
    if let Some(notice) = take_notice(request_id) {
        response
            .headers
            .push(("X-Mantice-Modality-Bridged".into(), notice));
    }
}
