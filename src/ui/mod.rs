use ratatui::style::Style;
use ratatui::text::{Line, Span};

pub mod backend;
pub mod bars;
pub mod context_menu;
pub mod dialog;
pub mod fuzzy;
pub mod help;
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

/// Splits `line` into styled spans, highlighting every case-insensitive occurrence of `query`.
pub fn highlight_line_spans(line: &str, query: &str, base: Style, hl: Style) -> Line<'static> {
    let q_lower = query.to_lowercase();
    if q_lower.is_empty() {
        return Line::styled(line.to_string(), base);
    }
    let lower = line.to_lowercase();
    let chars: Vec<char> = line.chars().collect();
    let q_char_len = q_lower.chars().count();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut cur_char = 0usize;
    let mut search_from = 0usize;

    while let Some(rel) = lower[search_from..].find(&q_lower) {
        let byte_pos = search_from + rel;
        let match_char_start = lower[..byte_pos].chars().count();
        let match_char_end = (match_char_start + q_char_len).min(chars.len());
        if match_char_start > cur_char {
            let before: String = chars[cur_char..match_char_start].iter().collect();
            spans.push(Span::styled(before, base));
        }
        if match_char_end > match_char_start {
            let matched: String = chars[match_char_start..match_char_end].iter().collect();
            spans.push(Span::styled(matched, hl));
        }
        cur_char = match_char_end;
        search_from = (byte_pos + q_lower.len()).max(byte_pos + 1);
        while search_from < lower.len() && !lower.is_char_boundary(search_from) {
            search_from += 1;
        }
        if search_from >= lower.len() {
            break;
        }
    }
    if cur_char < chars.len() {
        let tail: String = chars[cur_char..].iter().collect();
        spans.push(Span::styled(tail, base));
    }
    if spans.is_empty() {
        Line::styled(line.to_string(), base)
    } else {
        Line::from(spans)
    }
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
