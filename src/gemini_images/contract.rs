#[derive(Clone, Copy, PartialEq)]
pub(super) enum Model {
    NanoBanana21,
    ProImage,
}

// Google image-generation ratio tables, fetched 2026-10-11. These are
// model output dimensions, not ideal mathematical ratios or longest edges.
pub(super) const DIMENSIONS: &[(&str, u32, u32)] = &[
    ("1:1", 1024, 1024),
    ("1:4", 512, 2048),
    ("1:8", 384, 3072),
    ("2:3", 848, 1264),
    ("3:2", 1264, 848),
    ("3:4", 896, 1200),
    ("4:1", 2048, 512),
    ("4:3", 1200, 896),
    ("4:5", 928, 1152),
    ("5:4", 1152, 928),
    ("8:1", 3072, 384),
    ("9:16", 768, 1376),
    ("16:9", 1376, 768),
    ("21:9", 1584, 672),
];

pub(super) const REFERENCE_MIMES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/heic",
    "image/heif",
];

impl Model {
    pub(super) fn for_id(model: &str) -> Result<Self, String> {
        match model {
            "gemini-nano-banana-2.1" => Ok(Self::NanoBanana21),
            "gemini-3-pro-image" => Ok(Self::ProImage),
            _ => Err(format!(
                "Gemini image adapter has no documented contract for {model}"
            )),
        }
    }

    pub(super) fn supports_ratio(self, ratio: &str) -> bool {
        DIMENSIONS.iter().any(|(name, _, _)| *name == ratio)
            && (self == Self::NanoBanana21 || !matches!(ratio, "1:4" | "4:1" | "1:8" | "8:1"))
    }

    pub(super) fn sizes(self) -> &'static [&'static str] {
        &["1K", "2K", "4K"]
    }

    pub(super) fn levels(self) -> &'static [&'static str] {
        match self {
            Self::NanoBanana21 => &["minimal", "medium", "high"],
            // The current model-specific docs declare always-on thinking,
            // but no configurable levels for Pro Image. Do not infer them
            // from the generic ThinkingLevel enum or from Nano Banana.
            Self::ProImage => &[],
        }
    }

    pub(super) fn dimensions(self, size: &str) -> Option<(&'static str, &'static str)> {
        for (ratio, width, height) in DIMENSIONS {
            if !self.supports_ratio(ratio) {
                continue;
            }
            for (tier, factor) in [("1K", 1), ("2K", 2), ("4K", 4)] {
                if size == format!("{}x{}", width * factor, height * factor) {
                    return Some((ratio, tier));
                }
            }
        }
        None
    }
}
