use std::collections::HashSet;

use serde_json::Value;

use super::{GridMetrics, HintSession, HintTarget};

pub const HINT_ALPHABET: &[char] = &[
    's', 'a', 'd', 'f', 'j', 'k', 'l', 'e', 'w', 'c', 'm', 'p', 'g', 'h',
];

pub fn generate_labels(count: usize) -> Vec<String> {
    if count == 0 {
        return Vec::new();
    }
    let k = HINT_ALPHABET.len();
    if count <= k {
        return HINT_ALPHABET[..count]
            .iter()
            .map(|c| c.to_string())
            .collect();
    }
    if count <= k * k {
        // Reserve `prefixes` letters from the end of HINT_ALPHABET for 2-char codes,
        // keeping `singles = k - prefixes` home-row letters as 1-char codes.
        let prefixes = (count - k).div_ceil(k - 1).min(k);
        let singles = k - prefixes;
        let mut labels = Vec::with_capacity(count);
        for &c in &HINT_ALPHABET[..singles] {
            labels.push(c.to_string());
        }
        'outer: for &p in &HINT_ALPHABET[singles..] {
            for &s in HINT_ALPHABET {
                if labels.len() >= count {
                    break 'outer;
                }
                let mut code = String::with_capacity(2);
                code.push(p);
                code.push(s);
                labels.push(code);
            }
        }
        return labels;
    }
    let mut len = 3usize;
    let mut cap = k * k * k;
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

struct SlotAllocator {
    grid: GridMetrics,
    max_row: u16,
    occupied: HashSet<(u16, u16)>,
}

impl SlotAllocator {
    fn new(grid: GridMetrics) -> Self {
        Self {
            grid,
            max_row: grid.rows.saturating_sub(2).max(grid.row_offset),
            occupied: HashSet::new(),
        }
    }

    fn span_fits(&self, col: u16, row: u16, label_w: u16, max_col: u16) -> bool {
        if col > max_col || row < self.grid.row_offset || row > self.max_row {
            return false;
        }
        let lo = col.saturating_sub(1);
        let hi = (col + label_w).min(self.grid.cols.saturating_sub(1));
        (lo..=hi).all(|c| !self.occupied.contains(&(c, row)))
    }

    fn find_free_slot(&self, base_col: u16, base_row: u16, label_w: u16) -> Option<(u16, u16)> {
        let max_col = self.grid.cols.saturating_sub(label_w);
        ring_offsets(4).find_map(|(dc, dr)| {
            let c = base_col as i32 + dc;
            let r = base_row as i32 + dr;
            if c < 0 || r < self.grid.row_offset as i32 {
                return None;
            }
            let pos = (c as u16, r as u16);
            self.span_fits(pos.0, pos.1, label_w, max_col)
                .then_some(pos)
        })
    }

    fn occupy(&mut self, col: u16, row: u16, label_w: u16) {
        for dx in 0..label_w {
            self.occupied.insert((col + dx, row));
        }
    }
}

fn ring_offsets(max_radius: i32) -> impl Iterator<Item = (i32, i32)> {
    let mut offsets = vec![(0, 0)];
    for radius in 1..=max_radius {
        // Prefer same row first (right, then left).
        offsets.push((radius, 0));
        offsets.push((-radius, 0));
        // Then rows above/below along this Chebyshev ring.
        for dr in [radius, -radius] {
            offsets.push((0, dr));
            for step in 1..=radius {
                offsets.push((step, dr));
                offsets.push((-step, dr));
            }
        }
        // Remaining side cells on the ring.
        for dr_step in 1..radius {
            for dr in [dr_step, -dr_step] {
                offsets.push((radius, dr));
                offsets.push((-radius, dr));
            }
        }
    }
    offsets.into_iter()
}

pub(super) fn assign_cells_subset(
    targets: &mut [HintTarget],
    indices: &[usize],
    grid: GridMetrics,
) {
    let cw = grid.cell_w.max(1) as f64;
    let ch = grid.cell_h.max(1) as f64;
    let mut alloc = SlotAllocator::new(grid);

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
            .min(alloc.max_row);

        if let Some((col, row)) = alloc.find_free_slot(base_col, base_row, label_w) {
            alloc.occupy(col, row, label_w);
            t.col = col;
            t.row = row;
            t.visible = true;
        } else {
            t.visible = false;
        }
    }
}

/// All 26 lowercase letters ordered home-row first for conflict-free 1-char jump hints.
const JUMP_HINT_KEYS: &[char] = &[
    's', 'a', 'd', 'f', 'j', 'k', 'l', 'g', 'h', 'e', 'w', 'c', 'm', 'p', 'r', 'u', 'i', 'o', 'q',
    't', 'v', 'b', 'n', 'y', 'x', 'z',
];

#[derive(Debug, Clone)]
pub struct JumpWord {
    pub text: String,
    pub left: i32,
    pub top: i32,
    pub char_w: f64,
}

#[derive(Debug, Clone)]
pub struct JumpCandidate {
    pub target: HintTarget,
    pub words: Vec<JumpWord>,
}

#[derive(Debug)]
pub enum JumpMatchResult {
    NoMatches,
    Single(HintTarget),
    Hints(HintSession),
    TooMany,
}

pub fn parse_jump_candidates_json(raw: &str) -> (Vec<JumpCandidate>, i32, i32) {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return (Vec::new(), 0, 0);
    };
    let scroll_x = val.get("scrollX").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
    let scroll_y = val.get("scrollY").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
    let Some(arr) = val.get("items").and_then(|v| v.as_array()) else {
        return (Vec::new(), scroll_x, scroll_y);
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(x) = item.get("x").and_then(|v| v.as_i64()) else {
            continue;
        };
        let Some(y) = item.get("y").and_then(|v| v.as_i64()) else {
            continue;
        };
        let left = item.get("left").and_then(|v| v.as_i64()).unwrap_or(x) as i32;
        let top = item.get("top").and_then(|v| v.as_i64()).unwrap_or(y) as i32;
        let editable = item
            .get("editable")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let href = item
            .get("href")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let priority = item.get("priority").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let words: Vec<JumpWord> = item
            .get("words")
            .and_then(|v| v.as_array())
            .map(|ws| {
                ws.iter()
                    .filter_map(|w| {
                        if let Some(s) = w.as_str() {
                            return Some(JumpWord {
                                text: s.to_lowercase(),
                                left,
                                top,
                                char_w: 8.0,
                            });
                        }
                        let text = w.get("text")?.as_str()?.to_lowercase();
                        let wl = w
                            .get("left")
                            .and_then(|n| n.as_i64())
                            .unwrap_or(left as i64) as i32;
                        let wt = w.get("top").and_then(|n| n.as_i64()).unwrap_or(top as i64) as i32;
                        let char_w = w
                            .get("charW")
                            .and_then(|n| n.as_f64())
                            .filter(|&cw| cw.is_finite() && cw > 0.0)
                            .unwrap_or(8.0);
                        Some(JumpWord {
                            text,
                            left: wl,
                            top: wt,
                            char_w,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if words.is_empty() {
            continue;
        }
        out.push(JumpCandidate {
            target: HintTarget {
                label: String::new(),
                x: x as i32,
                y: y as i32,
                left,
                top,
                editable,
                href,
                priority,
                col: 0,
                row: 0,
                visible: false,
            },
            words,
        });
    }
    (out, scroll_x, scroll_y)
}

pub fn compute_jump_hints(
    candidates: &[JumpCandidate],
    query: &str,
    scroll_x: i32,
    scroll_y: i32,
    grid: GridMetrics,
) -> JumpMatchResult {
    let q = query.to_lowercase();
    if q.is_empty() {
        return JumpMatchResult::TooMany;
    }
    let mut matching: Vec<&JumpCandidate> = candidates
        .iter()
        .filter(|c| c.words.iter().any(|w| w.text.starts_with(&q)))
        .collect();
    if matching.is_empty() {
        return JumpMatchResult::NoMatches;
    }
    if matching.len() == 1 {
        return JumpMatchResult::Single(matching[0].target.clone());
    }

    let mut successors: HashSet<char> = HashSet::new();
    for c in &matching {
        for w in &c.words {
            if let Some(rest) = w.text.strip_prefix(&q) {
                if let Some(next_ch) = rest.chars().next() {
                    successors.insert(next_ch.to_ascii_lowercase());
                }
            }
        }
    }
    let available: Vec<char> = JUMP_HINT_KEYS
        .iter()
        .copied()
        .filter(|ch| !successors.contains(ch))
        .collect();

    if matching.len() > available.len() {
        return JumpMatchResult::TooMany;
    }

    let q_chars = q.chars().count() as f64;
    matching.sort_by_key(|a| std::cmp::Reverse(a.target.priority));
    let mut targets: Vec<HintTarget> = matching
        .into_iter()
        .zip(available)
        .map(|(c, key)| {
            let mut t = c.target.clone();
            if let Some(w) = c.words.iter().find(|w| w.text.starts_with(&q)) {
                t.left = w.left + (q_chars * w.char_w).round() as i32;
                t.top = w.top;
            }
            t.label = key.to_string();
            t
        })
        .collect();
    assign_cells(&mut targets, grid);
    JumpMatchResult::Hints(HintSession {
        targets,
        typed: String::new(),
        new_tab: false,
        yank: false,
        scroll_x,
        scroll_y,
        grid,
    })
}
