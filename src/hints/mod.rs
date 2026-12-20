mod layout;
mod scripts;

use layout::assign_cells_subset;
#[cfg(test)]
use layout::JumpWord;
pub use layout::{
    assign_cells, compute_jump_hints, generate_labels, parse_jump_candidates_json, JumpCandidate,
    JumpMatchResult, HINT_ALPHABET,
};
pub use scripts::{
    jump_heading_js, link_jump_highlight_js, link_jump_query_js, search_jump_js, search_next_js,
    search_page_js, text_jump_query_js, HINTS_QUERY_JS, INPUTS_QUERY_JS, LINKS_QUERY_JS,
    LINK_JUMP_CLEAR_HIGHLIGHT_JS, OUTLINE_QUERY_JS,
};

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct LinkEntry {
    pub idx: usize,
    pub title: String,
    pub href: String,
    pub alt: String,
}

pub fn parse_links_json(raw: &str) -> Vec<LinkEntry> {
    let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    arr.into_iter()
        .filter_map(|v| {
            let idx = v.get("idx")?.as_u64()? as usize;
            let title = v.get("title")?.as_str()?.to_string();
            let href = v
                .get("href")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            let alt = v
                .get("alt")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            Some(LinkEntry {
                idx,
                title,
                href,
                alt,
            })
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct OutlineEntry {
    pub idx: usize,
    pub title: String,
    pub subtitle: String,
    pub preview: String,
}

pub fn parse_outline_json(raw: &str) -> Vec<OutlineEntry> {
    let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    arr.into_iter()
        .filter_map(|v| {
            let idx = v.get("idx")?.as_u64()? as usize;
            let title = v.get("title")?.as_str()?.to_string();
            let subtitle = v
                .get("subtitle")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            let preview = v
                .get("preview")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            Some(OutlineEntry {
                idx,
                title,
                subtitle,
                preview,
            })
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct SearchMatch {
    pub node_idx: usize,
    pub utf16_start: usize,
    pub utf16_len: usize,
    pub word: String,
    pub pct: u8,
    pub heading: String,
    pub para: String,
    pub count: usize,
}

pub fn parse_search_matches_json(raw: &str) -> Vec<SearchMatch> {
    let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    arr.into_iter()
        .filter_map(|v| {
            let node_idx = v.get("idx")?.as_u64()? as usize;
            let utf16_start = v.get("utf16Start")?.as_u64()? as usize;
            let utf16_len = v.get("utf16Len")?.as_u64()? as usize;
            let word = v.get("word")?.as_str()?.to_string();
            let pct = v.get("pct").and_then(|n| n.as_u64()).unwrap_or(0).min(100) as u8;
            let heading = v
                .get("heading")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            let para = v.get("para")?.as_str()?.to_string();
            let count = v.get("count").and_then(|n| n.as_u64()).unwrap_or(1).max(1) as usize;
            Some(SearchMatch {
                node_idx,
                utf16_start,
                utf16_len,
                word,
                pct,
                heading,
                para,
                count,
            })
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct HintTarget {
    pub label: String,
    pub x: i32,
    pub y: i32,
    pub left: i32,
    pub top: i32,
    pub editable: bool,
    pub href: String,
    pub priority: i32,
    pub col: u16,
    pub row: u16,
    pub visible: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct GridMetrics {
    pub cell_w: u16,
    pub cell_h: u16,
    pub row_offset: u16,
    pub cols: u16,
    pub rows: u16,
    pub scale: f64,
}

#[derive(Debug, Clone)]
pub struct HintSession {
    pub targets: Vec<HintTarget>,
    pub typed: String,
    pub new_tab: bool,
    pub yank: bool,
    pub scroll_x: i32,
    pub scroll_y: i32,
    grid: GridMetrics,
}

impl HintSession {
    pub fn from_json(raw: &str, new_tab: bool, yank: bool, grid: GridMetrics) -> Option<Self> {
        let val: Value = serde_json::from_str(raw).ok()?;
        let scroll_x = val.get("scrollX").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let scroll_y = val.get("scrollY").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let arr = val.get("items")?.as_array()?;
        if arr.is_empty() {
            return None;
        }
        let mut targets = Vec::with_capacity(arr.len());
        for item in arr {
            targets.push(HintTarget {
                label: String::new(),
                x: item.get("x").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                y: item.get("y").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                left: item.get("left").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                top: item.get("top").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                editable: item
                    .get("editable")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                href: item
                    .get("href")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                priority: item.get("priority").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                col: 0,
                row: 0,
                visible: true,
            });
        }
        // Highest semantic priority gets the shortest home-row labels first.
        targets.sort_by_key(|t| (-t.priority, t.top, t.left, t.y, t.x));
        let labels = generate_labels(targets.len());
        for (t, label) in targets.iter_mut().zip(labels) {
            t.label = label;
        }
        assign_cells(&mut targets, grid);
        Some(Self {
            targets,
            typed: String::new(),
            new_tab,
            yank,
            scroll_x,
            scroll_y,
            grid,
        })
    }

    pub fn matching(&self) -> Vec<&HintTarget> {
        self.targets
            .iter()
            .filter(|t| t.label.starts_with(&self.typed))
            .collect()
    }

    /// Pushes a hint character. Returns `Some(target)` if a unique match is activated.
    pub fn push_char(&mut self, ch: char) -> Option<HintTarget> {
        let lower = ch.to_ascii_lowercase();
        if !HINT_ALPHABET.contains(&lower) {
            return None;
        }
        self.typed.push(lower);
        let matches: Vec<&HintTarget> = self.matching();
        if matches.len() == 1 && matches[0].label == self.typed {
            return Some(matches[0].clone());
        }
        if matches.is_empty() {
            self.typed.pop();
        } else {
            self.relayout();
        }
        None
    }

    pub fn backspace(&mut self) {
        self.typed.pop();
        self.relayout();
    }

    fn relayout(&mut self) {
        let mut active: Vec<usize> = Vec::new();
        for (i, t) in self.targets.iter_mut().enumerate() {
            if t.label.starts_with(&self.typed) {
                active.push(i);
            } else {
                t.visible = false;
            }
        }
        assign_cells_subset(&mut self.targets, &active, self.grid);
    }
}

pub fn render_hints(frame: &mut Frame, area: Rect, session: &HintSession) {
    let pill_bg = Color::Rgb(245, 205, 50);
    let matched_fg = Color::Rgb(120, 100, 30);
    let active_fg = Color::Rgb(15, 15, 20);

    for t in session.matching() {
        if !t.visible {
            continue;
        }
        let w = t.label.len() as u16;
        if t.row >= area.height || t.col + w > area.width {
            continue;
        }
        let rect = Rect::new(t.col, t.row, w, 1);
        let matched_len = session.typed.len().min(t.label.len());
        let (prefix, rest) = t.label.split_at(matched_len);
        let line = Line::from(vec![
            Span::styled(
                prefix.to_ascii_uppercase(),
                Style::default()
                    .fg(matched_fg)
                    .bg(pill_bg)
                    .add_modifier(Modifier::DIM),
            ),
            Span::styled(
                rest.to_ascii_uppercase(),
                Style::default()
                    .fg(active_fg)
                    .bg(pill_bg)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        frame.render_widget(Paragraph::new(line), rect);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_prefix_free_codes_up_to_200() {
        for count in [0, 1, 5, 14, 15, 50, 150, 196, 197, 200] {
            let labels = generate_labels(count);
            assert_eq!(labels.len(), count);
            if count == 50 {
                // Top-priority items get 1-char home-row labels.
                assert_eq!(labels[0].len(), 1);
                assert!(labels.iter().all(|l| l.len() <= 2));
            }
            if count == 150 {
                assert!(labels.iter().all(|l| l.len() <= 2));
            }
            for i in 0..labels.len() {
                for j in 0..labels.len() {
                    if i != j {
                        assert!(
                            !labels[j].starts_with(&labels[i]),
                            "label {} is prefix of {} for count={count}",
                            labels[i],
                            labels[j]
                        );
                    }
                }
            }
        }
    }

    fn mk_target(label: &str, left: i32, top: i32) -> HintTarget {
        HintTarget {
            label: label.into(),
            x: left + 4,
            y: top + 4,
            left,
            top,
            editable: false,
            href: String::new(),
            priority: 0,
            col: 0,
            row: 0,
            visible: true,
        }
    }

    #[test]
    fn nudges_colliding_hint_cells_with_horizontal_gap() {
        let grid = GridMetrics {
            cell_w: 8,
            cell_h: 16,
            row_offset: 1,
            cols: 80,
            rows: 24,
            scale: 1.0,
        };
        // Two targets at identical position: must not overlap or touch on the same row.
        let mut targets = vec![mk_target("sa", 80, 16), mk_target("sd", 80, 16)];
        assign_cells(&mut targets, grid);
        assert!(targets[0].visible && targets[1].visible);
        if targets[0].row == targets[1].row {
            let gap = targets[1].col.abs_diff(targets[0].col);
            assert!(
                gap >= 3,
                "expected >=1 empty cell between 2-char pills, got {targets:?}"
            );
        }

        // Second target starting 1 cell left of first pill must not partially overlap it.
        let mut overlap = vec![mk_target("sa", 80, 16), mk_target("sd", 72, 16)];
        assign_cells(&mut overlap, grid);
        assert!(overlap[0].visible && overlap[1].visible);
        if overlap[0].row == overlap[1].row {
            let a0 = overlap[0].col;
            let a1 = a0 + 2;
            let b0 = overlap[1].col;
            let b1 = b0 + 2;
            assert!(
                b1 < a0 || a1 < b0,
                "pills touched or overlapped: {overlap:?}"
            );
        }
    }

    #[test]
    fn hidden_dense_hint_reappears_when_filtered() {
        let grid = GridMetrics {
            cell_w: 8,
            cell_h: 16,
            row_offset: 1,
            cols: 6,
            rows: 3,
            scale: 1.0,
        };
        // Only 1 usable row (row 1) of width 6 -> fits at most 2 two-char pills with 1-cell gap.
        let raw = serde_json::json!({
            "items": [
                { "x": 4, "y": 4, "left": 0, "top": 0, "editable": false, "href": "" },
                { "x": 4, "y": 4, "left": 0, "top": 0, "editable": false, "href": "" },
                { "x": 4, "y": 4, "left": 0, "top": 0, "editable": false, "href": "" }
            ],
            "scrollX": 0,
            "scrollY": 0
        })
        .to_string();
        let mut sess = HintSession::from_json(&raw, false, false, grid).unwrap();
        // Assign 2-char labels: width 6 fits at most 2 two-char pills with a 1-cell gap.
        sess.targets[0].label = "sa".into();
        sess.targets[1].label = "sd".into();
        sess.targets[2].label = "da".into();
        sess.targets.push(mk_target("ds", 0, 0));
        sess.relayout();
        assert_eq!(sess.targets.iter().filter(|t| t.visible).count(), 2);
        assert!(!sess.targets[2].visible);

        assert!(sess.push_char('d').is_none());
        assert!(
            sess.targets[2].visible,
            "filtered target should become visible"
        );
    }

    #[test]
    fn parses_search_match_counts_and_scopes_reader_overlay() {
        let raw = serde_json::json!([
            {
                "idx": 0,
                "utf16Start": 4,
                "utf16Len": 4,
                "word": "rust",
                "pct": 12,
                "heading": "H2  Intro",
                "para": "rust and rust again",
                "count": 2
            },
            {
                "idx": 1,
                "utf16Start": 0,
                "utf16Len": 4,
                "word": "rust",
                "pct": 55,
                "heading": "",
                "para": "rust once"
            }
        ])
        .to_string();
        let parsed = parse_search_matches_json(&raw);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].count, 2);
        assert_eq!(parsed[1].count, 1);

        let page_js = search_page_js("rust");
        assert!(page_js.contains("__chrominal_reader"));
        assert!(page_js.contains("byBlock"));

        let jump_js = search_jump_js(0, 4, 4);
        assert!(jump_js.contains("__chrominal_reader"));
        assert!(jump_js.contains("reader.scrollBy"));

        let next_js = search_next_js("rust", false);
        assert!(next_js.contains("__chrominal_reader"));
        assert!(next_js.contains("reader.scrollBy"));
    }

    #[test]
    fn incremental_jump_excludes_successor_chars_and_activates_on_single_match() {
        let grid = GridMetrics {
            cell_w: 8,
            cell_h: 16,
            row_offset: 1,
            cols: 80,
            rows: 30,
            scale: 1.0,
        };
        let raw = serde_json::json!({
            "items": [
                { "x": 20, "y": 20, "left": 20, "top": 20, "priority": 100, "words": ["team"] },
                { "x": 60, "y": 20, "left": 60, "top": 20, "priority": 100, "words": ["terms"] },
                { "x": 100, "y": 20, "left": 100, "top": 20, "priority": 100, "words": ["testing"] },
                { "x": 140, "y": 20, "left": 140, "top": 20, "priority": 100, "words": ["tools"] },
                { "x": 180, "y": 20, "left": 180, "top": 20, "priority": 100, "words": ["top"] },
                { "x": 220, "y": 20, "left": 220, "top": 20, "priority": 100, "words": ["tracking"] }
            ],
            "scrollX": 0,
            "scrollY": 0
        })
        .to_string();
        let (cands, sx, sy) = parse_jump_candidates_json(&raw);
        assert_eq!(cands.len(), 6);

        // Query "t": successors are {'e', 'o', 'r'} -> 23 available >= 6 -> shows hints without e/o/r.
        match compute_jump_hints(&cands, "t", sx, sy, grid) {
            JumpMatchResult::Hints(sess) => {
                assert_eq!(sess.targets.len(), 6);
                for t in &sess.targets {
                    assert_eq!(t.label.len(), 1);
                    let ch = t.label.chars().next().unwrap();
                    assert!(
                        !matches!(ch, 'e' | 'o' | 'r'),
                        "label '{ch}' collided with successor"
                    );
                }
            }
            other => panic!("expected Hints, got {other:?}"),
        }

        // Query "te": 3 matches (team, terms, testing), successors {'a', 'r', 's'} excluded.
        match compute_jump_hints(&cands, "te", sx, sy, grid) {
            JumpMatchResult::Hints(sess) => {
                assert_eq!(sess.targets.len(), 3);
                // Pill sits right after "te": word.left (20) + 2 * char_w (8.0) = 36.
                assert_eq!(sess.targets[0].left, 36);
                for t in &sess.targets {
                    let ch = t.label.chars().next().unwrap();
                    assert!(
                        !matches!(ch, 'a' | 'r' | 's'),
                        "label '{ch}' collided with successor"
                    );
                }
            }
            other => panic!("expected Hints, got {other:?}"),
        }

        // Query "tea": 1 match -> Single("team").
        match compute_jump_hints(&cands, "tea", sx, sy, grid) {
            JumpMatchResult::Single(t) => assert_eq!(t.x, 20),
            other => panic!("expected Single, got {other:?}"),
        }

        // Query "tz": 0 matches -> NoMatches.
        assert!(matches!(
            compute_jump_hints(&cands, "tz", sx, sy, grid),
            JumpMatchResult::NoMatches
        ));

        // More matches than available keys -> TooMany.
        let many: Vec<JumpCandidate> = (0..28)
            .map(|i| JumpCandidate {
                target: mk_target("", i * 10, 20),
                words: vec![JumpWord {
                    text: "the".into(),
                    left: i * 10,
                    top: 20,
                    char_w: 8.0,
                }],
            })
            .collect();
        assert!(matches!(
            compute_jump_hints(&many, "t", 0, 0, grid),
            JumpMatchResult::TooMany
        ));
    }
}
