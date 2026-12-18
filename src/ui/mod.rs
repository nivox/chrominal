pub mod backend;
pub mod bars;
pub mod context_menu;
pub mod dialog;
pub mod fuzzy;
pub mod picker;
pub mod prompt;
pub mod reader;

/// Strips/replaces C0, C1, ESC, and DEL control characters from untrusted page strings.
pub fn sanitize(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let code = ch as u32;
        if code < 0x20 || code == 0x7f || (0x80..=0x9f).contains(&code) {
            if ch == '\t' || ch == '\n' || ch == '\r' {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_escape_and_control_chars() {
        assert_eq!(
            sanitize("Hello\x1b[31mWorld\x07\x7f\u{0085}!"),
            "Hello[31mWorld!"
        );
        assert_eq!(sanitize("Line1\nLine2\tTab"), "Line1 Line2 Tab");
    }
}
