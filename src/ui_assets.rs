pub const APP_SHELL: &str = include_str!("../ui/app.html");

use crate::plugin::UiAsset as Asset;

const JS: &str = "text/javascript; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const HTML: &str = "text/html; charset=utf-8";

macro_rules! assets {
    ($($path:literal => ($kind:expr, $file:literal)),* $(,)?) => {
        pub fn get(path: &str) -> Option<Asset> {
            let (content_type, body): (&str, &str) = match path {
                $($path => ($kind, include_str!($file)),)*
                _ => return None,
            };
            Some(Asset { content_type, body: body.as_bytes() })
        }
    };
}

assets! {
    "/ui/shared/tokens.css" => (CSS, "../ui/shared/tokens.css"),
    "/ui/shared/shell.css" => (CSS, "../ui/shared/shell.css"),
    "/ui/shared/data-table.css" => (CSS, "../ui/shared/data-table.css"),
    "/ui/shared/data-table.js" => (JS, "../ui/shared/data-table.js"),
    "/ui/shared/filter-select.css" => (CSS, "../ui/shared/filter-select.css"),
    "/ui/shared/filter-select.js" => (JS, "../ui/shared/filter-select.js"),
    "/ui/shared/filter-select-popover.js" => (JS, "../ui/shared/filter-select-popover.js"),
    "/ui/shared/app-shell.js" => (JS, "../ui/shared/app-shell.js"),
    "/ui/shared/favilla-connect.js" => (JS, "../ui/shared/favilla-connect.js"),
    "/ui/shared/session.js" => (JS, "../ui/shared/session.js"),
    "/ui/shared/reconcile.js" => (JS, "../ui/shared/reconcile.js"),
    "/ui/shared/live-state.js" => (JS, "../ui/shared/live-state.js"),
    "/ui/shared/router.js" => (JS, "../ui/shared/router.js"),
    "/ui/shared/confirm.js" => (JS, "../ui/shared/confirm.js"),
    "/ui/shared/provider-toggle.js" => (JS, "../ui/shared/provider-toggle.js"),
    "/ui/shared/icons.js" => (JS, "../ui/shared/icons.js"),
    "/ui/shared/route-forms.js" => (JS, "../ui/shared/route-forms.js"),
    "/ui/console/page.html" => (HTML, "../ui/console/page.html"),
    "/ui/console/app.js" => (JS, "../ui/console/app.js"),
    "/ui/console/providers.js" => (JS, "../ui/console/providers.js"),
    "/ui/console/plugins.js" => (JS, "../ui/console/plugins.js"),
    "/ui/console/plugin-auth.js" => (JS, "../ui/console/plugin-auth.js"),
    "/ui/console/plugins.css" => (CSS, "../ui/console/plugins.css"),
    "/ui/console/provider-form.js" => (JS, "../ui/console/provider-form.js"),
    "/ui/console/adapters.js" => (JS, "../ui/console/adapters.js"),
    "/ui/console/provider-editor.js" => (JS, "../ui/console/provider-editor.js"),
    "/ui/console/provider-health.js" => (JS, "../ui/console/provider-health.js"),
    "/ui/console/provider-presets.js" => (JS, "../ui/console/provider-presets.js"),
    "/ui/console/stats-range.js" => (JS, "../ui/console/stats-range.js"),
    "/ui/console/console.css" => (CSS, "../ui/console/console.css"),
    "/ui/users/app.js" => (JS, "../ui/users/app.js"),
    "/ui/users/page.html" => (HTML, "../ui/users/page.html"),
    "/ui/users/model.js" => (JS, "../ui/users/model.js"),
    "/ui/users/render.js" => (JS, "../ui/users/render.js"),
    "/ui/users/forms.js" => (JS, "../ui/users/forms.js"),
    "/ui/users/management.js" => (JS, "../ui/users/management.js"),
    "/ui/users/users.css" => (CSS, "../ui/users/users.css"),
    "/ui/statistics/model-stats.js" => (JS, "../ui/statistics/model-stats.js"),
    "/ui/statistics/activity-table.js" => (JS, "../ui/statistics/activity-table.js"),
    "/ui/playground/app.js" => (JS, "../ui/playground/app.js"),
    "/ui/playground/capabilities.js" => (JS, "../ui/playground/capabilities.js"),
    "/ui/playground/transport.js" => (JS, "../ui/playground/transport.js"),
    "/ui/benchmarks/app.js" => (JS, "../ui/benchmarks/app.js"),
    "/ui/benchmarks/model.js" => (JS, "../ui/benchmarks/model.js"),
    "/ui/benchmarks/page.html" => (HTML, "../ui/benchmarks/page.html"),
    "/ui/benchmarks/benchmarks.css" => (CSS, "../ui/benchmarks/benchmarks.css"),
    "/ui/usage/app.js" => (JS, "../ui/usage/app.js"),
    "/ui/usage/format.js" => (JS, "../ui/usage/format.js"),
    "/ui/usage/render.js" => (JS, "../ui/usage/render.js"),
    "/ui/usage/table.js" => (JS, "../ui/usage/table.js"),
    "/ui/usage/tables.js" => (JS, "../ui/usage/tables.js"),
    "/ui/usage/page.html" => (HTML, "../ui/usage/page.html"),
    "/ui/usage/usage.css" => (CSS, "../ui/usage/usage.css"),

    "/ui/routing/app.js" => (JS, "../ui/routing/app.js"),
    "/ui/routing/page.html" => (HTML, "../ui/routing/page.html"),
    "/ui/routing/deployment-editor.js" => (JS, "../ui/routing/deployment-editor.js"),
    "/ui/routing/destinations.js" => (JS, "../ui/routing/destinations.js"),
    "/ui/routing/dom.js" => (JS, "../ui/routing/dom.js"),
    "/ui/routing/drag.js" => (JS, "../ui/routing/drag.js"),
    "/ui/routing/editor.js" => (JS, "../ui/routing/editor.js"),
    "/ui/routing/error-dialog.js" => (JS, "../ui/routing/error-dialog.js"),
    "/ui/routing/moves.js" => (JS, "../ui/routing/moves.js"),
    "/ui/routing/execution-chain.js" => (JS, "../ui/routing/execution-chain.js"),
    "/ui/routing/live.js" => (JS, "../ui/routing/live.js"),
    "/ui/routing/orbs.js" => (JS, "../ui/routing/orbs.js"),
    "/ui/routing/ping.js" => (JS, "../ui/routing/ping.js"),
    "/ui/routing/priorities.js" => (JS, "../ui/routing/priorities.js"),
    "/ui/routing/reasoning.js" => (JS, "../ui/routing/reasoning.js"),
    "/ui/routing/provider-controls.js" => (JS, "../ui/routing/provider-controls.js"),
    "/ui/routing/provider-switch.js" => (JS, "../ui/routing/provider-switch.js"),
    "/ui/routing/publish.js" => (JS, "../ui/routing/publish.js"),
    "/ui/routing/route-create.js" => (JS, "../ui/routing/route-create.js"),
    "/ui/routing/route-header.js" => (JS, "../ui/routing/route-header.js"),
    "/ui/routing/setup-strip.js" => (JS, "../ui/routing/setup-strip.js"),
    "/ui/routing/model-catalog.js" => (JS, "../ui/routing/model-catalog.js"),
    "/ui/routing/model-version.js" => (JS, "../ui/routing/model-version.js"),
    "/ui/routing/mutations.js" => (JS, "../ui/routing/mutations.js"),
    "/ui/routing/render-arena.js" => (JS, "../ui/routing/render-arena.js"),
    "/ui/routing/render-chain.js" => (JS, "../ui/routing/render-chain.js"),
    "/ui/routing/render-tier.js" => (JS, "../ui/routing/render-tier.js"),
    "/ui/routing/render-core.js" => (JS, "../ui/routing/render-core.js"),
    "/ui/routing/render-events.js" => (JS, "../ui/routing/render-events.js"),
    "/ui/routing/store.js" => (JS, "../ui/routing/store.js"),
    "/ui/routing/suggestions.js" => (JS, "../ui/routing/suggestions.js"),
    "/ui/routing/validation.js" => (JS, "../ui/routing/validation.js"),
    "/ui/routing/arena.css" => (CSS, "../ui/routing/arena.css"),
    "/ui/routing/cards.css" => (CSS, "../ui/routing/cards.css"),
    "/ui/routing/panels.css" => (CSS, "../ui/routing/panels.css"),
    "/ui/routing/routing.css" => (CSS, "../ui/routing/routing.css"),
    "/ui/routing/resources.css" => (CSS, "../ui/routing/resources.css"),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assets_are_embedded_with_safe_mime_types() {
        let script = get("/ui/routing/app.js").unwrap();
        assert_eq!(script.content_type, JS);
        assert!(String::from_utf8_lossy(script.body).contains("startLiveEvents"));
        let execution = get("/ui/routing/execution-chain.js").unwrap();
        assert_eq!(execution.content_type, JS);
        assert!(String::from_utf8_lossy(execution.body).contains("executionStages"));
        let catalog = get("/ui/routing/model-catalog.js").unwrap();
        assert_eq!(catalog.content_type, JS);
        assert!(String::from_utf8_lossy(catalog.body).contains("fillModelSelect"));
        let version = get("/ui/routing/model-version.js").unwrap();
        assert_eq!(version.content_type, JS);
        assert!(String::from_utf8_lossy(version.body).contains("applyModelVersion"));
        let style = get("/ui/shared/shell.css").unwrap();
        assert_eq!(style.content_type, CSS);
        let router = get("/ui/shared/router.js").unwrap();
        assert_eq!(router.content_type, JS);
        assert!(String::from_utf8_lossy(router.body).contains("navigate"));
        assert!(APP_SHELL.contains("id=\"view\""));
        let console_fragment = get("/ui/console/page.html").unwrap();
        assert_eq!(console_fragment.content_type, HTML);
        let console = get("/ui/console/app.js").unwrap();
        assert!(String::from_utf8_lossy(console.body).contains("export async function mount"));
        let users = get("/ui/users/app.js").unwrap();
        assert!(String::from_utf8_lossy(users.body).contains("/admin/users?range="));
        let model_stats = get("/ui/statistics/model-stats.js").unwrap();
        assert!(String::from_utf8_lossy(model_stats.body).contains("mountModelStats"));
        assert!(get("/ui/routing/missing.js").is_none());
    }

    fn collect_ui_files(dir: &std::path::Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).expect("ui directory readable") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                collect_ui_files(&path, out);
            } else {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                let suffix = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                let test_or_meta = name.contains(".test.") || name == "app.html";
                if matches!(suffix, "js" | "css" | "html") && !test_or_meta {
                    out.push(format!(
                        "/ui/{}",
                        path.strip_prefix(dir.parent().unwrap())
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/")
                    ));
                }
            }
        }
    }

    #[test]
    fn every_ui_file_is_served() {
        let mut files = Vec::new();
        collect_ui_files(std::path::Path::new("ui"), &mut files);
        files.sort();
        assert!(!files.is_empty(), "ui directory must contain assets");
        let missing: Vec<&str> = files
            .iter()
            .map(String::as_str)
            .filter(|path| get(path).is_none())
            .collect();
        assert!(missing.is_empty(), "unregistered ui assets: {missing:?}");
    }
}
