use super::ManticePlugin;
use std::fmt::Write;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UiPage {
    Console,
    Routing,
}

pub struct UiAsset {
    pub content_type: &'static str,
    pub body: &'static [u8],
}

impl dyn ManticePlugin + '_ {
    pub fn extra_head_tags(&self, page: UiPage) -> String {
        let mut html = String::new();
        for (paths, prefix, suffix) in [
            (
                self.extra_page_styles(page),
                "<link rel=\"stylesheet\" href=\"",
                "\">",
            ),
            (
                self.extra_page_scripts(page),
                "<script type=\"module\" src=\"",
                "\"></script>",
            ),
        ] {
            for path in paths {
                if path.starts_with("/ui/plugins/")
                    && path.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.')
                    })
                {
                    let _ = writeln!(html, "{prefix}{path}{suffix}");
                }
            }
        }
        html
    }
}
