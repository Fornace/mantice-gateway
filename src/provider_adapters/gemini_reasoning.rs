//! Google OpenAI compatibility emits included thought summaries as a literal
//! <thought> block in content, observed on the real 2026-10-06 categorizer.
//! Separate that exact wire framing at the gateway, sharing the existing
//! incremental delimiter parser for streams.
use super::*;

pub(crate) fn with_gemini_reasoning(
    adapter: Arc<CompiledAdapter>,
) -> Result<Arc<CompiledAdapter>, String> {
    let mut adapter = (*adapter).clone();
    for (program, path) in [
        (&mut adapter.response, "/choices/*/message"),
        (&mut adapter.stream, "/choices/*/delta"),
    ] {
        let rule = rules::compile(&object([
            ("op", Json::string("extract_delimited")),
            ("path", Json::string(path)),
            ("field", Json::string("content")),
            ("open", Json::string("<thought>")),
            ("close", Json::string("</thought>")),
            ("target_field", Json::string("reasoning_content")),
            ("apis", Json::Array(vec![Json::string("openai-chat")])),
        ]))?;
        program.rules.insert(0, rule);
    }
    Ok(Arc::new(adapter))
}
