#[derive(Clone, Copy, PartialEq)]
pub(super) enum Model {
    NanoBanana3,
    NanoBanana21,
    ProImage,
}

// Google image-generation ratio tables for Nano Banana 2.1 / 3 Pro Image,
// fetched 2026-10-11. These are model output dimensions, not ideal mathematical
// ratios or longest edges.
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

// Google image-generation ratio table for Nano Banana 3, fetched 2026-12-16.
// Tuple: (ratio, 1K w, 1K h, 2K w, 2K h). 4K is 2x 2K and 8K is 4x 2K.
const NB3_DIMENSIONS: &[(&str, u32, u32, u32, u32)] = &[
    ("1:1", 1024, 1024, 2048, 2048),
    ("1:4", 512, 2048, 1024, 4096),
    ("1:8", 352, 2816, 704, 5632),
    ("2:3", 832, 1248, 1664, 2496),
    ("3:2", 1248, 832, 2496, 1664),
    ("3:4", 864, 1152, 1752, 2336),
    ("4:1", 2048, 512, 4096, 1024),
    ("4:3", 1152, 864, 2336, 1752),
    ("4:5", 895, 1120, 1817, 2272),
    ("5:4", 1120, 895, 2272, 1817),
    ("8:1", 2816, 352, 5632, 704),
    ("9:16", 756, 1344, 1530, 2720),
    ("16:9", 1344, 756, 2720, 1530),
    ("21:9", 1493, 640, 3061, 1312),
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
            "gemini-nano-banana-3" => Ok(Self::NanoBanana3),
            "gemini-nano-banana-2.1" => Ok(Self::NanoBanana21),
            "gemini-3-pro-image" => Ok(Self::ProImage),
            _ => Err(format!(
                "Gemini image adapter has no documented contract for {model}"
            )),
        }
    }

    pub(super) fn supports_ratio(self, ratio: &str) -> bool {
        DIMENSIONS.iter().any(|(name, _, _)| *name == ratio)
            && (matches!(self, Self::NanoBanana3 | Self::NanoBanana21)
                || !matches!(ratio, "1:4" | "4:1" | "1:8" | "8:1"))
    }

    pub(super) fn sizes(self) -> &'static [&'static str] {
        match self {
            Self::NanoBanana3 => &["1K", "2K", "4K", "8K"],
            Self::NanoBanana21 | Self::ProImage => &["1K", "2K", "4K"],
        }
    }

    pub(super) fn output_formats(self) -> &'static [&'static str] {
        match self {
            Self::NanoBanana3 => &["jpeg", "png"],
            Self::NanoBanana21 | Self::ProImage => &["jpeg"],
        }
    }

    pub(super) fn supports_background(self) -> bool {
        self == Self::NanoBanana3
    }

    pub(super) fn levels(self) -> &'static [&'static str] {
        match self {
            Self::NanoBanana3 | Self::NanoBanana21 => &["minimal", "medium", "high"],
            // The current model-specific docs declare always-on thinking,
            // but no configurable levels for Pro Image. Do not infer them
            // from the generic ThinkingLevel enum or from Nano Banana.
            Self::ProImage => &[],
        }
    }

    pub(super) fn size_entries(self) -> Vec<(&'static str, &'static str, u32, u32)> {
        if self == Self::NanoBanana3 {
            NB3_DIMENSIONS
                .iter()
                .flat_map(|&(ratio, w1, h1, w2, h2)| {
                    [
                        (ratio, "1K", w1, h1),
                        (ratio, "2K", w2, h2),
                        (ratio, "4K", w2 * 2, h2 * 2),
                        (ratio, "8K", w2 * 4, h2 * 4),
                    ]
                })
                .collect()
        } else {
            DIMENSIONS
                .iter()
                .filter(|(ratio, _, _)| self.supports_ratio(ratio))
                .flat_map(|&(ratio, width, height)| {
                    [("1K", 1), ("2K", 2), ("4K", 4)]
                        .into_iter()
                        .map(move |(tier, factor)| (ratio, tier, width * factor, height * factor))
                })
                .collect()
        }
    }

    pub(super) fn dimensions(self, size: &str) -> Option<(&'static str, &'static str)> {
        self.size_entries()
            .into_iter()
            .find(|&(_, _, width, height)| size == format!("{width}x{height}"))
            .map(|(ratio, tier, _, _)| (ratio, tier))
    }
}
