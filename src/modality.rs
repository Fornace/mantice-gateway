//! What kinds of content a request actually carries.
//!
//! The gateway used to ask one question — "is any part non-text?" — which was
//! enough to skip a route and nothing else. Bridging needs the kind, because an
//! image goes to a describer, audio goes to a transcriber, and a route's card
//! speaks about one modality at a time.
//!
//! Classification is deliberately structural and total: a part this gateway has
//! never seen still resolves to `Opaque` rather than being mistaken for text.
//! Guessing "text" about unknown bytes is how a transcript silently loses
//! content, which is the failure class docs/gateway-reliability-invariant.md
//! ranks worst.

use crate::*;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Modality {
    Image,
    Audio,
    Video,
    /// Documents and any other non-text part whose kind we cannot name.
    Opaque,
}

impl Modality {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Audio => "audio",
            Self::Video => "video",
            Self::Opaque => "file",
        }
    }

    /// The model-card capability key that describes reading this modality.
    /// `vision` is the historical name for image input and stays as it is:
    /// `/v1/models` derives `input_modalities` from it.
    pub(crate) fn card_capability(self) -> &'static str {
        match self {
            Self::Image => "vision",
            Self::Audio => "audio",
            Self::Video => "video",
            Self::Opaque => "files",
        }
    }
}

/// Modality of one content part, or `None` when the part is text.
///
/// The part `type` is checked first because every protocol spells its own
/// (`image_url`, `input_image`, `image`, `input_audio`, `video_url`,
/// `input_file`, `document`). A data URL's own media type is the fallback, and
/// anything left that is not text is `Opaque` rather than ignored.
pub(crate) fn part_modality(part: &Json) -> Option<Modality> {
    if provider_adapters::text_part_str(part).is_some() {
        return None;
    }
    let Json::Object(_) = part else {
        return Some(Modality::Opaque);
    };
    let kind = part
        .get("type")
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    for (needle, modality) in [
        ("image", Modality::Image),
        ("audio", Modality::Audio),
        ("video", Modality::Video),
        ("file", Modality::Opaque),
        ("document", Modality::Opaque),
    ] {
        if kind.contains(needle) {
            return Some(modality);
        }
    }
    Some(media_type_modality(part).unwrap_or(Modality::Opaque))
}

/// Media type of an embedded `data:` URL, wherever the protocol hid it.
fn media_type_modality(part: &Json) -> Option<Modality> {
    let url = nested_url(part)?;
    let media = url.strip_prefix("data:")?.split([';', ',']).next()?;
    let (top, _) = media.split_once('/')?;
    match top.to_ascii_lowercase().as_str() {
        "image" => Some(Modality::Image),
        "audio" => Some(Modality::Audio),
        "video" => Some(Modality::Video),
        _ => None,
    }
}

/// Protocols nest the payload one level down under their own key, so look for a
/// url/data string in the part itself and in any single-level object member.
pub(crate) fn nested_url(part: &Json) -> Option<&str> {
    for key in ["url", "data", "file_data", "file_url"] {
        if let Some(url) = part.get(key).and_then(Json::as_str) {
            return Some(url);
        }
    }
    let Json::Object(fields) = part else {
        return None;
    };
    fields.values().find_map(|value| {
        ["url", "data", "file_data", "file_url"]
            .iter()
            .find_map(|key| value.get(key).and_then(Json::as_str))
    })
}

mod walk;
pub(crate) use walk::{each_part, each_part_mut};

/// Every modality this request carries, empty when it is text only.
pub(crate) fn request_modalities(body: &Json) -> BTreeSet<Modality> {
    let mut found = BTreeSet::new();
    each_part(body, |part| {
        if let Some(modality) = part_modality(part) {
            found.insert(modality);
        }
    });
    found
}
