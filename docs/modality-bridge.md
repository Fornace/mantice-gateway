---
date: 2026-09-14
status: implemented
---

# Carrying content the chosen model cannot read

A model group is an availability decision. It was never a claim that every
route in it reads the same content parts, so a heterogeneous group normally
mixes a vision model with a text-only one, and `/v1/models` advertises
`input_modalities: ["text","image"]` when *any* enabled route reads images.

Before this, a request carrying a screenshot met three separate failures.

1. Selection never looked at the request's content, so the image was spent on
   whichever route sat at priority 0. When that route was text-only the upload
   was guaranteed to fail, and the whole transcript was sent again for the next
   candidate.
2. Exhaustion returned the upstream's own words. z.ai's is
   `{"code":"1210","message":"messages.content.type is invalid, allowed values:
   ['text']"}`, which the installed pi-ai matchers classify as neither overflow
   nor retryable. The turn died.
3. The image stayed in the client's transcript. Every later turn resent it and
   died the same way, so one screenshot ended the session.

## Three mechanisms, in the order they fire

**Rank by evidence.** `routing::rank_for_content` orders candidates when the
request carries non-text parts. A route with evidence it *cannot* read the
content sorts behind the entire chain, including fallback groups; everything
else keeps the operator's chain order with positive evidence first inside each
group. Nothing is ever excluded — `e17c9f4` deleted card-based pre-flight
filters because cards lie, and that stays true: a demoted route is still
attempted, and a group whose cards are all wrong behaves exactly as before.
Ordering a route last costs latency, dropping it costs availability.

This is also what makes the operator's existing fallback chain modality-aware.
A primary group with no image-reading route now reaches a fallback group's
vision route before its own text-only routes, with no new configuration.

**Evidence is three-state.** `ModalityEvidence` is `Reads`, `Unknown` or
`DoesNotRead`. `Unknown` has to exist: the builtin family table answers
`vision: false` for any model it does not recognize, and says nothing at all
about audio or video. A boolean would file a brand-new multimodal model
alongside a measured text-only one and send content to neither. Only a
*described* model — operator card, learned inventory, or a matched family —
can produce `DoesNotRead`.

**Bridge as last resort.** When every route that answered has refused the
content, `modality_bridge::substitute` asks a model that *can* read it to
describe it, replaces the part with that description, and retries. The request
then succeeds on a route that could never have succeeded as sent.

## What keeps the bridge honest

The substituted text says, in the transcript the model reads, that it is a
description produced by another model and not the original content. A model
asked "what colour is this" answers from a description and says so, rather than
inventing a perception it never had. The response also carries
`X-Mantice-Modality-Bridged: parts=N;kinds=...;describer=...`, so the client's
machinery knows too. Dropping the part instead would be the silent wrong answer
that `gateway-reliability-invariant.md` ranks worst; this is the opposite of it.

A part that cannot be described is left in place, never removed. Refusing is
better than losing content quietly.

## What keeps the bridge cheap

A bridge call is a real model call the client did not ask for, on a request
that was already failing, so it must never become the expensive part of an
outage.

- It fires only at chain exhaustion. While any candidate remains, a route that
  natively reads the content is a better answer than a description of it.
- It is built like `inference::error_classifier`: its own minimal request,
  buffered OpenAI-compatible transport only, never re-entering the inference
  entry point, no deployment param overrides, no tools, no history.
- Route health stays neutral. The describer call is the gateway's errand and
  must not move the health of a route the client chose.
- Bounds: $0.02 per call, 240 calls and $2.00 per hour, 4 concurrent. Past any
  bound the gateway declines to bridge and returns the honest refusal.
- Descriptions are cached by content hash for 24h. An agent resends its whole
  transcript every turn, so one screenshot pasted at turn 3 would otherwise be
  described again on every turn after. It is described once.

A describer failure is not an incident: the caller falls back to the refusal,
so the bridge can never make a request worse than it was.

## Every modality, not just images

`Modality` is `Image`, `Audio`, `Video` or `Opaque`, classified structurally
from the part `type` across both protocols (`image_url`, `input_image`,
`image`, `input_audio`, `video_url`, `input_file`, `document`) and from an
embedded `data:` URL's own media type. A part this gateway has never seen
resolves to `Opaque` rather than being mistaken for text.

Ranking, the refusal contract and the bridge are all written against that enum,
so they already work for audio and video. What follows the cards is *coverage*,
not mechanism: only image input has a family table behind it (`vision`), so
today an audio request to a group with no audio route refuses honestly —
`"audio input is not supported by …"` — because no catalog group claims
`capabilities.audio`. The moment an operator cards a model with
`capabilities.audio` or `capabilities.video`, that modality ranks and bridges
with no further code.
