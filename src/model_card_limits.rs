use crate::*;
pub(crate) type BuiltinModelProfile = (u64, u64, u64, bool, bool, bool);

/// Profile for a model this gateway recognizes by family.
///
/// `None` means the family table did not match, which is a different fact from
/// every flag being false: the model may do anything, we simply have no card
/// for it yet. Callers that read a capability must keep the two apart — the
/// generic fallback says `vision: false` about a model nobody has ever
/// described, and treating that as "cannot read images" would be a claim the
/// table never made.
pub(crate) fn known_model_profile(model: &str) -> Option<BuiltinModelProfile> {
    Some(
        if model.starts_with("gpt-6") || model.starts_with("gpt-5.6") {
            (1_050_000, 128_000, 8_192, true, false, true)
        } else if model.starts_with("gpt-5.4") || model.starts_with("gpt-5") {
            (400_000, 128_000, 8_192, true, false, true)
        } else if model.starts_with("o1") || model.starts_with("o3") || model.starts_with("o4") {
            (200_000, 100_000, 8_192, true, false, false)
        } else if model.starts_with("claude-haiku-5-5") || model.starts_with("claude-fable-5") {
            (1_000_000, 128_000, 4_096, true, false, true)
        } else if model.starts_with("claude-") {
            (200_000, 64_000, 4_096, false, true, false)
        } else if model == "gemini-nano-banana-3" {
            (131_072, 65_536, 4_096, true, true, true)
        } else if model == "gemini-nano-banana-2.1" {
            (131_072, 32_768, 4_096, true, true, true)
        } else if model.starts_with("gemini-3-pro-image") {
            (65_536, 32_768, 4_096, true, true, true)
        } else if model.starts_with("gemini-3.1-flash-lite-image") {
            (128_000, 32_768, 4_096, true, true, true)
        } else if model.starts_with("gemini-4-neon")
            || model.starts_with("gemini-4-hydrogen")
            || model.starts_with("gemini-4-helium")
            || model.starts_with("gemini-helium")
        {
            (1_048_576, 65_536, 4_096, true, false, true)
        } else if model.starts_with("gemini-3.8-flash")
            || model.starts_with("gemini-4-argon")
            || model.starts_with("gemini-4-carbon")
        {
            (1_000_000, 65_536, 4_096, true, false, true)
        } else if model.starts_with("gemini-") {
            (1_000_000, 65_536, 4_096, true, true, true)
        } else if model.starts_with("grok-4") {
            (256_000, 65_536, 8_192, true, true, true)
        } else if model.starts_with("glm-5.3") {
            (
                1_000_000,
                128_000,
                128_000,
                true,
                true,
                model.contains("flash"),
            )
        } else if model.starts_with("glm-5.2") {
            (1_000_000, 128_000, 128_000, true, true, false)
        } else if model.starts_with("glm-5") {
            (0, 0, 128_000, true, true, false)
        } else if model == "k3" || model.starts_with("kimi-k3") {
            (1_048_576, 1_048_576, 131_072, true, false, true)
        } else if model.starts_with("kimi-") {
            (256_000, 0, 4_096, true, true, false)
        } else if model.starts_with("qwen3.8-max") {
            (1_000_000, 131_072, 4_096, true, true, true)
        } else if model.starts_with("qwen3.6")
            || model.starts_with("qwen3.7-plus")
            || model.starts_with("qwen3.8")
        {
            (1_000_000, 65_536, 4_096, true, true, true)
        } else if model.starts_with("deepseek-v4") {
            (1_000_000, 393_216, 8_192, true, true, false)
        } else if model.starts_with("qwen-max") {
            (32_768, 8_192, DEFAULT_OUTPUT_TOKENS, false, true, false)
        } else if model.starts_with("qwen") || model.starts_with("deepseek") {
            (131_072, 8_192, DEFAULT_OUTPUT_TOKENS, false, true, false)
        } else {
            return None;
        },
    )
}

/// The generic profile used when no family matches. Callers that only need
/// numbers keep their old behavior through this.
pub(crate) fn builtin_model_profile(model: &str) -> BuiltinModelProfile {
    known_model_profile(model).unwrap_or((0, 0, DEFAULT_OUTPUT_TOKENS, false, true, false))
}
