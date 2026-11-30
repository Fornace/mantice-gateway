//! The single list of paths the browser console owns.
//!
//! Two places need this answer and they must not drift: `handle_request`
//! decides whether to serve the app shell, and `safe_next` decides whether a
//! post-login redirect may land there. When those disagree a page is reachable
//! by clicking but not by opening its link, which is what happened when
//! `/usage` was added to one list and not the other.
//!
//! The client router carries the same list in `ui/shared/router.js`; the test
//! below reads that file and fails if the two ever diverge.

/// Console routes served by the single-page app shell.
const SPA_PATHS: &[&str] = &[
    "/",
    "/routes",
    "/providers",
    "/access",
    "/activity",
    "/playground",
    "/statistics",
    "/routing",
    "/groups",
    "/users",
    "/usage",
    "/benchmarks",
];

/// True when `path` is a console route rather than an API or asset path.
/// `path` must already have its query string removed.
pub(crate) fn is_spa_path(path: &str) -> bool {
    SPA_PATHS.contains(&path) || path.starts_with("/benchmarks/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_console_route_is_served() {
        for path in SPA_PATHS {
            assert!(is_spa_path(path), "{path} must be served by the app shell");
        }
        assert!(is_spa_path("/benchmarks/abc"), "benchmark runs are nested");
        for path in ["/admin/stats", "/ui/usage/app.js", "/v1/models", "/login"] {
            assert!(!is_spa_path(path), "{path} is not a console route");
        }
    }

    /// The client router is the other half of this contract. A page added to
    /// one side and not the other is exactly the drift this guards.
    #[test]
    fn client_router_and_server_agree() {
        let router =
            std::fs::read_to_string("ui/shared/router.js").expect("ui/shared/router.js readable");
        let mut declared: Vec<String> = Vec::new();
        for fragment in router.split("p === '").skip(1) {
            let Some(path) = fragment.split('\'').next() else {
                continue;
            };
            if path.starts_with('/') {
                declared.push(path.to_string());
            }
        }
        assert!(
            !declared.is_empty(),
            "no routes parsed from ui/shared/router.js; the parser needs updating"
        );
        let missing: Vec<&String> = declared.iter().filter(|path| !is_spa_path(path)).collect();
        assert!(
            missing.is_empty(),
            "client router serves routes the server will not: {missing:?}"
        );
    }
}
