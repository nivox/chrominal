use std::collections::HashSet;

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use serde_json::Value;

pub const HINT_ALPHABET: &[char] = &['a', 's', 'd', 'f', 'g', 'h', 'j', 'k', 'l'];

pub const HINTS_QUERY_JS: &str = r#"
(() => {
  /* __chrominal_hints */
  const selector = 'a[href],button,input,select,textarea,[role="button"],[role="link"],[role="tab"],[role="menuitem"],[onclick],[tabindex],label,summary';
  const items = [];
  const vw = window.innerWidth || 800;
  const vh = window.innerHeight || 600;
  const visit = (root, ox, oy) => {
    const els = root.querySelectorAll(selector);
    for (const el of els) {
      const rect = el.getBoundingClientRect();
      if (rect.width < 2 || rect.height < 2) continue;
      const left = rect.left + ox;
      const top = rect.top + oy;
      const cx = left + rect.width / 2;
      const cy = top + rect.height / 2;
      if (cx < 0 || cy < 0 || cx > vw || cy > vh) continue;
      const style = window.getComputedStyle(el);
      if (style.visibility === 'hidden' || style.display === 'none' || parseFloat(style.opacity) === 0) continue;
      const tag = (el.tagName || '').toUpperCase();
      const editable = tag === 'TEXTAREA' || !!el.isContentEditable || (tag === 'INPUT' && !['button','submit','reset','checkbox','radio'].includes((el.type||'text').toLowerCase()));
      items.push({
        x: Math.round(cx),
        y: Math.round(cy),
        left: Math.round(left),
        top: Math.round(top),
        editable,
        href: el.href || ''
      });
      if (el.shadowRoot) visit(el.shadowRoot, ox, oy);
    }
    for (const iframe of root.querySelectorAll('iframe')) {
      try {
        if (iframe.contentDocument) {
          const r = iframe.getBoundingClientRect();
          visit(iframe.contentDocument, ox + r.left, oy + r.top);
        }
      } catch (_) {}
    }
  };
  visit(document, 0, 0);
  return JSON.stringify({ items, scrollX: Math.round(window.scrollX), scrollY: Math.round(window.scrollY) });
})()
"#;

#[derive(Debug, Clone)]
pub struct HintTarget {
    pub label: String,
    pub x: i32,
    pub y: i32,
    pub left: i32,
    pub top: i32,
    pub editable: bool,
    pub href: String,
    pub col: u16,
    pub row: u16,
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
        let labels = generate_labels(arr.len());
        let mut targets = Vec::with_capacity(arr.len());
        for (item, label) in arr.iter().zip(labels) {
            targets.push(HintTarget {
                label,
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
                col: 0,
                row: 0,
            });
        }
        assign_cells(&mut targets, grid);
        Some(Self {
            targets,
            typed: String::new(),
            new_tab,
            yank,
            scroll_x,
            scroll_y,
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
        }
        None
    }

    pub fn backspace(&mut self) {
        self.typed.pop();
    }
}

/// Generates `count` prefix-free labels from `HINT_ALPHABET` (`asdfghjkl`).
pub fn generate_labels(count: usize) -> Vec<String> {
    if count == 0 {
        return Vec::new();
    }
    let k = HINT_ALPHABET.len();
    let mut len = 1usize;
    let mut cap = k;
    while cap < count {
        len += 1;
        cap *= k;
    }
    let mut labels = Vec::with_capacity(count);
    for idx in 0..count {
        let mut n = idx;
        let mut chars = vec!['a'; len];
        for pos in (0..len).rev() {
            chars[pos] = HINT_ALPHABET[n % k];
            n /= k;
        }
        labels.push(chars.into_iter().collect());
    }
    labels
}

pub fn assign_cells(targets: &mut [HintTarget], grid: GridMetrics) {
    let cw = grid.cell_w.max(1) as f64;
    let ch = grid.cell_h.max(1) as f64;
    let max_row = grid.rows.saturating_sub(2).max(grid.row_offset);
    let mut occupied: HashSet<(u16, u16)> = HashSet::new();

    for t in targets.iter_mut() {
        let label_w = t.label.len() as u16;
        let max_col = grid.cols.saturating_sub(label_w);
        let mut col = (((t.left as f64) * grid.scale / cw).floor().max(0.0) as u16).min(max_col);
        let mut row = (grid.row_offset
            + ((t.top as f64) * grid.scale / ch).floor().max(0.0) as u16)
            .min(max_row);

        // Nudge collisions by 1 cell horizontally/vertically.
        let mut attempts = 0;
        while occupied.contains(&(col, row)) && attempts < 16 {
            if col < max_col {
                col += 1;
            } else if row < max_row {
                row += 1;
                col = 0;
            } else {
                break;
            }
            attempts += 1;
        }
        for dx in 0..label_w {
            occupied.insert((col + dx, row));
        }
        t.col = col;
        t.row = row;
    }
}

pub fn render_hints(frame: &mut Frame, area: Rect, session: &HintSession) {
    let pill_bg = Color::Rgb(245, 205, 50);
    let matched_fg = Color::Rgb(120, 100, 30);
    let active_fg = Color::Rgb(15, 15, 20);

    for t in session.matching() {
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
        for count in [0, 1, 5, 9, 10, 50, 81, 82, 200] {
            let labels = generate_labels(count);
            assert_eq!(labels.len(), count);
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

    #[test]
    fn nudges_colliding_hint_cells() {
        let mut targets = vec![
            HintTarget {
                label: "aa".into(),
                x: 10,
                y: 10,
                left: 8,
                top: 16,
                editable: false,
                href: String::new(),
                col: 0,
                row: 0,
            },
            HintTarget {
                label: "as".into(),
                x: 10,
                y: 10,
                left: 8,
                top: 16,
                editable: false,
                href: String::new(),
                col: 0,
                row: 0,
            },
        ];
        assign_cells(
            &mut targets,
            GridMetrics {
                cell_w: 8,
                cell_h: 16,
                row_offset: 1,
                cols: 80,
                rows: 24,
                scale: 1.0,
            },
        );
        assert_ne!(
            (targets[0].col, targets[0].row),
            (targets[1].col, targets[1].row)
        );
    }
}
