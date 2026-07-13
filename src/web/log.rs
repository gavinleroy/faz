//! Watcher output lines -> HTML for the web Building log. The web pane is
//! a *log*, not a terminal: colors survive (SGR -> spans), clears don't.

/// Convert one line's ANSI codes to HTML spans; the converter escapes HTML
/// itself. Falls back to the escaped plain text on any parse failure.
pub fn line_html(ansi: &str, plain: &str) -> String {
    ansi_to_html::convert(ansi).unwrap_or_else(|_| escape(plain))
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sgr_colors_become_spans() {
        let html = line_html("\x1b[31merror\x1b[0m: boom", "error: boom");
        assert!(html.contains("<span"), "colored span in: {html}");
        assert!(html.contains("error"));
    }

    #[test]
    fn html_in_output_is_escaped() {
        let html = line_html("<script>alert(1)</script>", "<script>alert(1)</script>");
        assert!(!html.contains("<script"), "escaped: {html}");
    }

    #[test]
    fn plain_lines_pass_through() {
        assert_eq!(line_html("Compiling faz", "Compiling faz"), "Compiling faz");
    }
}
