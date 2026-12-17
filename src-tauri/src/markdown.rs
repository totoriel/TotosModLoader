//! Turns a mod's README (Markdown, written by anyone) into HTML that is safe to
//! show inside the app: no scripts, no event handlers, no `javascript:` links,
//! no relative links that could point into the app itself.

use pulldown_cmark::{Options, Parser, html};

pub fn to_safe_html(markdown: &str) -> String {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_FOOTNOTES);
    let mut unsafe_html = String::new();
    html::push_html(&mut unsafe_html, Parser::new_ext(markdown, options));

    ammonia::Builder::default()
        .url_relative(ammonia::UrlRelative::Deny)
        .link_rel(Some("noopener noreferrer"))
        .clean(&unsafe_html)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_formatting_and_drops_anything_dangerous() {
        let html = to_safe_html(
            "# Title\n\n**bold** [site](https://example.com) [bad](javascript:alert(1)) [inner](/settings)\n\n\
             ![pic](https://example.com/a.png)\n\n<script>alert(1)</script>\n\n<img src=x onerror=alert(1)>\n\n\
             | a | b |\n|---|---|\n| 1 | 2 |",
        );
        assert!(html.contains("<h1>Title</h1>"));
        assert!(html.contains("<strong>bold</strong>"));
        assert!(html.contains(r#"href="https://example.com""#));
        assert!(html.contains(r#"src="https://example.com/a.png""#));
        assert!(html.contains("<table>"));
        assert!(!html.contains("<script"));
        assert!(!html.contains("onerror"));
        assert!(!html.contains("javascript:"));
        assert!(!html.contains(r#"href="/settings""#));
    }
}
