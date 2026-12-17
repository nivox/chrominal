use std::collections::HashSet;

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use serde_json::Value;

pub const HINT_ALPHABET: &[char] = &[
    's', 'a', 'd', 'f', 'j', 'k', 'l', 'e', 'w', 'c', 'm', 'p', 'g', 'h',
];

pub const HINTS_QUERY_JS: &str = r#"
(() => {
  /* __chrominal_hints */
  const selector = 'a[href],button,input,select,textarea,[role="button"],[role="link"],[role="tab"],[role="menuitem"],[onclick],[tabindex]:not([tabindex="-1"]),label,summary';
  const items = [];
  const vw = window.innerWidth || 800;
  const vh = window.innerHeight || 600;
  const visit = (root, ox, oy) => {
    const els = root.querySelectorAll(selector);
    for (const el of els) {
      if (el.disabled) continue;
      const rect = el.getBoundingClientRect();
      if (rect.width < 2 || rect.height < 2) continue;
      const left = rect.left + ox;
      const top = rect.top + oy;
      const cx = left + rect.width / 2;
      const cy = top + rect.height / 2;
      if (cx < 0 || cy < 0 || cx > vw || cy > vh) continue;
      const style = window.getComputedStyle(el);
      if (style.visibility === 'hidden' || style.display === 'none' || style.pointerEvents === 'none' || parseFloat(style.opacity) === 0) continue;
      const hit = root.elementFromPoint ? root.elementFromPoint(cx - ox, cy - oy) : null;
      if (hit && hit !== el && !el.contains(hit) && !hit.contains(el)) continue;
      const tag = (el.tagName || '').toUpperCase();
      const editable = tag === 'TEXTAREA' || !!el.isContentEditable || (tag === 'INPUT' && !['button','submit','reset','checkbox','radio'].includes((el.type||'text').toLowerCase()));
      const rx = Math.round(cx);
      const ry = Math.round(cy);
      const entry = {
        x: rx,
        y: ry,
        left: Math.round(left),
        top: Math.round(top),
        editable,
        href: el.href || ''
      };
      const dup = items.findIndex((p) => Math.abs(p.x - rx) <= 4 && Math.abs(p.y - ry) <= 4);
      if (dup !== -1) {
        if (editable && !items[dup].editable) items[dup] = entry;
      } else {
        items.push(entry);
      }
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
                col: 0,
                row: 0,
                visible: true,
            });
        }
        targets.sort_by_key(|t| (t.top, t.left, t.y, t.x));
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
    let all: Vec<usize> = (0..targets.len()).collect();
    assign_cells_subset(targets, &all, grid);
}

fn assign_cells_subset(targets: &mut [HintTarget], indices: &[usize], grid: GridMetrics) {
    let cw = grid.cell_w.max(1) as f64;
    let ch = grid.cell_h.max(1) as f64;
    let max_row = grid.rows.saturating_sub(2).max(grid.row_offset);
    let mut occupied: HashSet<(u16, u16)> = HashSet::new();

    for &idx in indices {
        let t = &mut targets[idx];
        let label_w = t.label.len() as u16;
        if label_w == 0 || label_w > grid.cols {
            t.visible = false;
            continue;
        }
        let max_col = grid.cols.saturating_sub(label_w);
        let base_col = (((t.left as f64) * grid.scale / cw).floor().max(0.0) as u16).min(max_col);
        let base_row = (grid.row_offset
            + ((t.top as f64) * grid.scale / ch).floor().max(0.0) as u16)
            .min(max_row);

        if let Some((col, row)) = find_free_slot(
            base_col, base_row, label_w, max_col, max_row, grid, &occupied,
        ) {
            for dx in 0..label_w {
                occupied.insert((col + dx, row));
            }
            t.col = col;
            t.row = row;
            t.visible = true;
        } else {
            t.visible = false;
        }
    }
}

fn span_fits(
    col: u16,
    row: u16,
    label_w: u16,
    max_col: u16,
    max_row: u16,
    grid: GridMetrics,
    occupied: &HashSet<(u16, u16)>,
) -> bool {
    if col > max_col || row < grid.row_offset || row > max_row {
        return false;
    }
    let lo = col.saturating_sub(1);
    let hi = (col + label_w).min(grid.cols.saturating_sub(1));
    for c in lo..=hi {
        if occupied.contains(&(c, row)) {
            return false;
        }
    }
    true
}

fn find_free_slot(
    base_col: u16,
    base_row: u16,
    label_w: u16,
    max_col: u16,
    max_row: u16,
    grid: GridMetrics,
    occupied: &HashSet<(u16, u16)>,
) -> Option<(u16, u16)> {
    const MAX_RADIUS: i32 = 4;
    let try_offset = |dc: i32, dr: i32| -> Option<(u16, u16)> {
        let c = base_col as i32 + dc;
        let r = base_row as i32 + dr;
        if c < 0 || r < grid.row_offset as i32 {
            return None;
        }
        let (cu, ru) = (c as u16, r as u16);
        if span_fits(cu, ru, label_w, max_col, max_row, grid, occupied) {
            Some((cu, ru))
        } else {
            None
        }
    };

    if let Some(pos) = try_offset(0, 0) {
        return Some(pos);
    }
    for radius in 1..=MAX_RADIUS {
        // Prefer same row first (right, then left).
        if let Some(pos) = try_offset(radius, 0).or_else(|| try_offset(-radius, 0)) {
            return Some(pos);
        }
        // Then rows above/below along this Chebyshev ring.
        for dr in [radius, -radius] {
            if let Some(pos) = try_offset(0, dr) {
                return Some(pos);
            }
            for step in 1..=radius {
                if let Some(pos) = try_offset(step, dr).or_else(|| try_offset(-step, dr)) {
                    return Some(pos);
                }
            }
        }
        // Remaining side cells on the ring.
        for dr_step in 1..radius {
            for dr in [dr_step, -dr_step] {
                if let Some(pos) = try_offset(radius, dr).or_else(|| try_offset(-radius, dr)) {
                    return Some(pos);
                }
            }
        }
    }
    None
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
            if count == 150 {
                assert!(labels.iter().all(|l| l.len() == 2));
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
}
