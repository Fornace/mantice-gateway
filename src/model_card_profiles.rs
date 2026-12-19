use crate::*;
pub(crate) fn reasoning_profile(model: &str) -> Json {
    let lowercase = model.to_ascii_lowercase();
    let model = normalize_family(&lowercase);
    // Claude thinking/effort and Haiku migration docs, read 2026-10-20:
    // adaptive + medium by default; disabled is valid through high effort.
    if model == "claude-haiku-5-5" {
        return object([
            ("mode", Json::string("hybrid")),
            ("default_enabled", Json::Bool(true)),
            ("default_effort", Json::string("medium")),
            (
                "efforts",
                Json::Array(
                    ["low", "medium", "high", "xhigh", "max"]
                        .into_iter()
                        .map(Json::string)
                        .collect(),
                ),
            ),
            ("toggle_parameter", Json::string("thinking.type")),
            ("effort_parameter", Json::string("output_config.effort")),
        ]);
    }
    if model.starts_with("claude-fable-5") {
        return object([
            ("mode", Json::string("always_on")),
            ("default_enabled", Json::Bool(true)),
            ("default_effort", Json::string("medium")),
            (
                "efforts",
                Json::Array(
                    ["low", "medium", "high", "xhigh", "max"]
                        .into_iter()
                        .map(Json::string)
                        .collect(),
                ),
            ),
            ("effort_parameter", Json::string("output_config.effort")),
        ]);
    }
    if model.starts_with("gpt-6-astra") {
        return object([
            ("mode", Json::string("always_on")),
            ("default_enabled", Json::Bool(true)),
            ("default_effort", Json::string("low")),
            (
                "efforts",
                Json::Array(
                    ["low", "medium", "high", "xhigh", "max"]
                        .into_iter()
                        .map(Json::string)
                        .collect(),
                ),
            ),
            ("effort_parameter", Json::string("reasoning.effort")),
        ]);
    }
    if model.starts_with("gpt-5.6") || model.starts_with("gpt-6") {
        return object([
            ("mode", Json::string("hybrid")),
            ("default_enabled", Json::Bool(true)),
            ("default_effort", Json::string("medium")),
            (
                "efforts",
                Json::Array(
                    ["none", "low", "medium", "high", "xhigh", "max"]
                        .into_iter()
                        .map(Json::string)
                        .collect(),
                ),
            ),
            ("effort_parameter", Json::string("reasoning.effort")),
            ("mode_parameter", Json::string("reasoning.mode")),
        ]);
    }
    if matches!(model, "gemini-nano-banana-3" | "gemini-nano-banana-2.1")
        || model.starts_with("gemini-3.1-flash-image")
        || model.starts_with("gemini-3.1-flash-lite-image")
    {
        let banana = matches!(model, "gemini-nano-banana-3" | "gemini-nano-banana-2.1");
        let levels = if banana {
            vec!["minimal", "medium", "high"]
        } else {
            vec!["minimal", "high"]
        };
        return object([
            ("mode", Json::string("always_on")),
            ("default_enabled", Json::Bool(true)),
            (
                "default_effort",
                Json::string(if banana { "medium" } else { "minimal" }),
            ),
            (
                "efforts",
                Json::Array(levels.into_iter().map(Json::string).collect()),
            ),
            (
                "effort_parameter",
                Json::string("generationConfig.thinkingConfig.thinkingLevel"),
            ),
            ("normalization", Json::string("xhigh/max map to high")),
        ]);
    }
    if model.starts_with("gemini-4-helium") || model.starts_with("gemini-helium") {
        return object([
            ("mode", Json::string("always_on")),
            ("default_enabled", Json::Bool(true)),
            ("default_effort", Json::string("high")),
            (
                "efforts",
                Json::Array(
                    ["minimal", "low", "medium", "high", "xhigh"]
                        .into_iter()
                        .map(Json::string)
                        .collect(),
                ),
            ),
            (
                "effort_parameter",
                Json::string("generationConfig.thinkingConfig.thinkingLevel"),
            ),
            ("normalization", Json::string("max maps to xhigh")),
        ]);
    }
    if model.starts_with("gemini-4-neon") || model.starts_with("gemini-4-hydrogen") {
        return object([
            ("mode", Json::string("always_on")),
            ("default_enabled", Json::Bool(true)),
            ("default_effort", Json::string("high")),
            (
                "efforts",
                Json::Array(
                    ["low", "medium", "high", "xhigh"]
                        .into_iter()
                        .map(Json::string)
                        .collect(),
                ),
            ),
            (
                "effort_parameter",
                Json::string("generationConfig.thinkingConfig.thinkingLevel"),
            ),
            ("normalization", Json::string("max maps to xhigh")),
        ]);
    }
    if model.starts_with("gemini-3.8-flash")
        || model.starts_with("gemini-4-argon")
        || model.starts_with("gemini-4-carbon")
    {
        return object([
            ("mode", Json::string("hybrid")),
            ("default_enabled", Json::Bool(true)),
            ("default_effort", Json::string("medium")),
            (
                "efforts",
                Json::Array(
                    ["low", "medium", "high"]
                        .into_iter()
                        .map(Json::string)
                        .collect(),
                ),
            ),
            (
                "effort_parameter",
                Json::string("generationConfig.thinkingConfig.thinkingLevel"),
            ),
            ("normalization", Json::string("xhigh/max map to high")),
        ]);
    }
    if model.starts_with("glm-5.3") {
        return object([
            // Hybrid, not always_on: the profile declares a thinking toggle,
            // and z.ai accepts `thinking: {"type":"disabled"}` for glm-5.3
            // (verified live 2026-10-02 on the coding endpoint: 24-token
            // budget yields a complete answer instead of pure reasoning).
            ("mode", Json::string("hybrid")),
            ("default_enabled", Json::Bool(true)),
            ("default_effort", Json::string("max")),
            (
                "efforts",
                Json::Array(
                    ["low", "high", "max"]
                        .into_iter()
                        .map(Json::string)
                        .collect(),
                ),
            ),
            ("toggle_parameter", Json::string("thinking.type")),
            ("effort_parameter", Json::string("reasoning_effort")),
        ]);
    }
    if model.starts_with("glm-5.2") {
        return object([
            ("mode", Json::string("hybrid")),
            ("default_enabled", Json::Bool(true)),
            ("default_effort", Json::string("max")),
            (
                "efforts",
                Json::Array(["high", "max"].into_iter().map(Json::string).collect()),
            ),
            ("toggle_parameter", Json::string("thinking.type")),
            ("effort_parameter", Json::string("reasoning_effort")),
        ]);
    }
    if model == "k3" || model.starts_with("kimi-k3") {
        return object([
            ("mode", Json::string("always_on")),
            ("default_enabled", Json::Bool(true)),
            ("default_effort", Json::string("max")),
            (
                "efforts",
                Json::Array(
                    ["low", "high", "max"]
                        .into_iter()
                        .map(Json::string)
                        .collect(),
                ),
            ),
            ("effort_parameter", Json::string("reasoning_effort")),
            (
                "normalization",
                Json::string("deployment policy can pin an effort"),
            ),
        ]);
    }
    if model.starts_with("grok-4") {
        return object([
            ("mode", Json::string("hybrid")),
            ("default_enabled", Json::Bool(true)),
            ("default_effort", Json::string("high")),
            (
                "efforts",
                Json::Array(
                    ["low", "medium", "high", "xhigh"]
                        .into_iter()
                        .map(Json::string)
                        .collect(),
                ),
            ),
            ("effort_parameter", Json::string("reasoning_effort")),
        ]);
    }
    if model.starts_with("deepseek-v4") {
        return object([
            ("mode", Json::string("hybrid")),
            ("default_enabled", Json::Bool(true)),
            ("default_effort", Json::string("high")),
            (
                "efforts",
                Json::Array(
                    ["low", "medium", "high", "xhigh", "max"]
                        .into_iter()
                        .map(Json::string)
                        .collect(),
                ),
            ),
            ("toggle_parameter", Json::string("enable_thinking")),
            ("effort_parameter", Json::string("reasoning_effort")),
            (
                "normalization",
                Json::string("low/medium map to high; xhigh maps to max"),
            ),
        ]);
    }
    if model.starts_with("qwen3.6") || model.starts_with("qwen3.7-plus") {
        return object([
            ("mode", Json::string("hybrid")),
            ("default_enabled", Json::Bool(true)),
            ("toggle_parameter", Json::string("enable_thinking")),
        ]);
    }
    object([("mode", Json::string("unknown"))])
}
