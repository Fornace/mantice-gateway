//! Documented OpenAI model identities and option constants shared with admission.
use crate::*;

pub(super) const PARAMETERS: &[&str] = &[
    "quality",
    "size",
    "aspect_ratio",
    "aspect",
    "background",
    "output_format",
    "output_compression",
    "moderation",
    "partial_images",
    "n",
    "response_format",
];
pub(super) const STANDARD_QUALITIES: &[&str] = &["low", "medium", "high", "auto"];
pub(super) const EXTENDED_QUALITIES: &[&str] = &["low", "medium", "high", "xhigh", "max", "auto"];
pub(super) const COMPLEXITIES: &[&str] = &["low", "medium", "high"];
pub(super) const STANDARD_SIZES: &[&str] = &["auto", "1024x1024", "1536x1024", "1024x1536"];
pub(super) const TIERS: &[&str] = &["1K", "2K", "4K"];
pub(super) const BACKGROUNDS: &[&str] = &["auto", "opaque", "transparent"];
pub(super) const OUTPUT_FORMATS: &[&str] = &["png", "jpeg", "webp"];
pub(super) const DEFAULT_FORMAT: &str = "png";
pub(super) const COMPRESSED_FORMATS: &[&str] = &["jpeg", "webp"];
pub(super) const TRANSPARENT_FORMATS: &[&str] = &["png", "webp"];
pub(super) const MODERATIONS: &[&str] = &["auto", "low"];
pub(super) const RESPONSE_FORMATS: &[&str] = &["b64_json"];
pub(super) const FIDELITIES: &[&str] = &["low", "high"];
pub(super) const MAX_N: u64 = 10;
pub(super) const MAX_INPUT_IMAGES: usize = 16;
pub(super) const MAX_PROMPT_CHARS: usize = 32_000;
pub(super) const MAX_IMAGE_URL_BYTES: usize = 20_971_520;
pub(super) const MAX_COMPRESSION: u64 = 100;
pub(super) const MAX_PARTIAL_IMAGES: u64 = 3;
pub(super) const SIZE_MULTIPLE: u64 = 16;
pub(super) const MAX_EDGE: u64 = 3840;
pub(super) const MIN_PIXELS: u64 = 655_360;
pub(super) const MAX_PIXELS: u64 = 8_294_400;
pub(super) const MAX_RATIO: u64 = 3;

pub(super) struct ModelSpec {
    extended_quality: bool,
    pub(super) arbitrary_size: bool,
    pub(super) fidelities: &'static [&'static str],
    pub(super) complexities: &'static [&'static str],
}
impl ModelSpec {
    pub(super) fn qualities(&self) -> &'static [&'static str] {
        if self.extended_quality {
            EXTENDED_QUALITIES
        } else {
            STANDARD_QUALITIES
        }
    }
}

pub(super) fn model_spec(model: &str) -> Option<ModelSpec> {
    let (extended_quality, arbitrary_size, fidelities, complexities) = match model {
        "gpt-image-2.6-sunburst" => (false, false, &[][..], COMPLEXITIES),
        "gpt-image-2.5-sunburst"
        | "gpt-image-2.5-sunburst-2026-09-08"
        | "gpt-image-2.5-flare"
        | "gpt-image-2.5-flare-2026-09-08" => (true, true, &[][..], &[][..]),
        "gpt-image-2" | "gpt-image-2-2026-04-21" => (false, true, &[][..], &[][..]),
        "gpt-image-1" | "gpt-image-1.5" => (false, false, FIDELITIES, &[][..]),
        "gpt-image-1-mini" => (false, false, &FIDELITIES[..1], &[][..]),
        // An unversioned latest alias has only the shared documented contract.
        "chatgpt-image-latest" => (false, false, &[][..], &[][..]),
        _ => return None,
    };
    Some(ModelSpec {
        extended_quality,
        arbitrary_size,
        fidelities,
        complexities,
    })
}

pub(crate) fn catalog_fields(model: &str) -> Json {
    let Some(spec) = model_spec(model) else {
        return object([
            ("supported", Json::Bool(false)),
            ("parameters", strings(&[])),
        ]);
    };
    let mut parameters = PARAMETERS.to_vec();
    parameters.extend(["prompt", "image_urls", "mask", "user", "stream"]);
    if !spec.fidelities.is_empty() {
        parameters.push("input_fidelity");
    }
    if !spec.complexities.is_empty() {
        parameters.push("complexity");
    }
    let mut constraints = object([
        ("output_format", strings(OUTPUT_FORMATS)),
        ("background", strings(BACKGROUNDS)),
        ("moderation", strings(MODERATIONS)),
        ("response_format", strings(RESPONSE_FORMATS)),
        ("stream", Json::Bool(false)),
        (
            "output_compression",
            object([
                ("min", Json::number(0)),
                ("max", Json::number(MAX_COMPRESSION)),
                ("requires_output_format", strings(COMPRESSED_FORMATS)),
            ]),
        ),
        (
            "partial_images",
            object([
                ("min", Json::number(0)),
                ("max", Json::number(0)),
                ("delivery", Json::string("final_image_only")),
            ]),
        ),
        ("transparent_output_formats", strings(TRANSPARENT_FORMATS)),
        ("prompt_max_characters", Json::number(MAX_PROMPT_CHARS)),
        ("image_url_max_bytes", Json::number(MAX_IMAGE_URL_BYTES)),
        ("masks", Json::Bool(true)),
        (
            "mask_semantics",
            Json::string(
                "edit only; PNG with alpha, same size as the first image, transparent = edit; provider guidance, pixels outside the mask are not preserved",
            ),
        ),
    ]);
    if let Json::Object(fields) = &mut constraints {
        if !spec.fidelities.is_empty() {
            fields.insert("input_fidelity".into(), strings(spec.fidelities));
        }
        if !spec.complexities.is_empty() {
            fields.insert("complexity".into(), strings(spec.complexities));
        }
    }
    let mut size = object([
        ("values", strings(STANDARD_SIZES)),
        (
            "tiers",
            strings(if spec.arbitrary_size {
                TIERS
            } else {
                &TIERS[..1]
            }),
        ),
        ("custom_dimensions", Json::Bool(spec.arbitrary_size)),
        (
            "aspect_ratio",
            Json::string(if spec.arbitrary_size {
                "W:H, 1:3..3:1"
            } else {
                "1:1, 3:2, 2:3"
            }),
        ),
        (
            "tier_mapping",
            Json::string(if spec.arbitrary_size {
                "long edge 1024/2048/3840; clamp to pixel bounds; round to multiples of 16; default aspect 1:1"
            } else {
                "1K uses standard size for exact aspect 1:1, 3:2 or 2:3; default aspect 1:1"
            }),
        ),
    ]);
    if spec.arbitrary_size
        && let Json::Object(fields) = &mut size
    {
        fields.insert("max_edge".into(), Json::number(MAX_EDGE));
        fields.insert("multiple".into(), Json::number(SIZE_MULTIPLE));
        fields.insert("min_pixels".into(), Json::number(MIN_PIXELS));
        fields.insert("max_pixels".into(), Json::number(MAX_PIXELS));
        fields.insert("max_aspect_ratio".into(), Json::number(MAX_RATIO));
        fields.insert(
            "experimental_above_pixels".into(),
            Json::number(2560_u64 * 1440),
        );
    }
    let mut defaults = object([
        ("quality", Json::string("auto")),
        ("size", Json::string("auto")),
        ("background", Json::string("auto")),
        ("output_format", Json::string(DEFAULT_FORMAT)),
        ("output_compression", Json::number(MAX_COMPRESSION)),
        ("moderation", Json::string("auto")),
        ("partial_images", Json::number(0)),
        ("n", Json::number(1)),
    ]);
    if let Json::Object(fields) = &mut defaults {
        if !spec.fidelities.is_empty() {
            fields.insert("input_fidelity".into(), Json::string("low"));
        }
        if !spec.complexities.is_empty() {
            fields.insert("complexity".into(), Json::string("high"));
        }
    }
    object([
        (
            "application",
            Json::string(if !spec.complexities.is_empty() {
                "documented_native_api; upstream_provider_unverified; runtime_qualification_required"
            } else {
                "documented_native_api; runtime_qualification_required"
            }),
        ),
        ("parameters", strings(&parameters)),
        ("qualities", strings(spec.qualities())),
        (
            "n",
            object([("min", Json::number(1)), ("max", Json::number(MAX_N))]),
        ),
        ("max_input_images", Json::number(MAX_INPUT_IMAGES)),
        ("size", size),
        ("defaults", defaults),
        ("option_constraints", constraints),
    ])
}

fn strings(values: &[&str]) -> Json {
    Json::Array(values.iter().map(|value| Json::string(*value)).collect())
}
