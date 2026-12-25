use std::collections::HashSet;

use serde_json::Value;

use super::sprite::{badge_dims, effective_badge_scale};
use super::{GridMetrics, HintSession, HintTarget};

pub const HINT_ALPHABET: &[char] = &[
    's', 'a', 'd', 'f', 'j', 'k', 'l', 'e', 'w', 'c', 'm', 'p', 'g', 'h',
];

#[cfg(test)]
pub fn generate_labels(count: usize) -> Vec<String> {
    generate_labels_with(count, HINT_ALPHABET)
}

pub fn generate_labels_with(count: usize, alphabet: &[char]) -> Vec<String> {
    let alphabet = if alphabet.len() < 2 {
        HINT_ALPHABET
    } else {
        alphabet
    };
    if count == 0 {
        return Vec::new();
    }
    let k = alphabet.len();
    if count <= k {
        return alphabet[..count].iter().map(|c| c.to_string()).collect();
    }
    if count <= k * k {
        return generate_two_char_labels(count, alphabet);
    }
    generate_multi_char_labels(count, alphabet)
}

fn generate_two_char_labels(count: usize, alphabet: &[char]) -> Vec<String> {
    let k = alphabet.len();
    // Reserve `prefixes` letters from the end of `alphabet` for 2-char codes,
    // keeping `singles = k - prefixes` home-row letters as 1-char codes.
    let prefixes = (count - k).div_ceil(k - 1).min(k);
    let singles = k - prefixes;
    let mut labels = Vec::with_capacity(count);
    for &c in &alphabet[..singles] {
        labels.push(c.to_string());
    }
    'outer: for &p in &alphabet[singles..] {
        for &s in alphabet {
            if labels.len() >= count {
                break 'outer;
            }
            let mut code = String::with_capacity(2);
            code.push(p);
            code.push(s);
            labels.push(code);
        }
    }
    labels
}

fn generate_multi_char_labels(count: usize, alphabet: &[char]) -> Vec<String> {
    let k = alphabet.len();
    let mut len = 3usize;
    let mut cap = k * k * k;
    while cap < count {
        len += 1;
        cap *= k;
    }
    let mut labels = Vec::with_capacity(count);
    for idx in 0..count {
        let mut n = idx;
        let mut chars = vec![alphabet[0]; len];
        for pos in (0..len).rev() {
            chars[pos] = alphabet[n % k];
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

#[derive(Debug, Clone, Copy)]
struct PxBox {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

impl PxBox {
    fn overlaps_with_gap(&self, other: &PxBox, gap: u32) -> bool {
        self.x < other.x.saturating_add(other.w).saturating_add(gap)
            && other.x < self.x.saturating_add(self.w).saturating_add(gap)
            && self.y < other.y.saturating_add(other.h).saturating_add(gap)
            && other.y < self.y.saturating_add(self.h).saturating_add(gap)
    }
}

struct PxAllocator {
    vp_left: u32,
    vp_top: u32,
    vp_right: u32,
    vp_bottom: u32,
    gap: u32,
    placed: Vec<PxBox>,
}

impl PxAllocator {
    fn new(grid: GridMetrics, px_scale: f64) -> Self {
        let cw = grid.cell_w.max(1) as u32;
        let ch = grid.cell_h.max(1) as u32;
        let vp_top = (grid.row_offset as u32) * ch;
        let vp_bottom = (grid.rows.saturating_sub(1).max(grid.row_offset + 1) as u32) * ch;
        let vp_right = (grid.cols as u32) * cw;
        Self {
            vp_left: 0,
            vp_top,
            vp_right,
            vp_bottom,
            gap: (2.0 * px_scale.max(0.5)).round().max(1.0) as u32,
            placed: Vec::new(),
        }
    }

    fn fits(&self, b: PxBox) -> bool {
        if b.x < self.vp_left
            || b.y < self.vp_top
            || b.x.saturating_add(b.w) > self.vp_right
            || b.y.saturating_add(b.h) > self.vp_bottom
        {
            return false;
        }
        self.placed
            .iter()
            .all(|p| !p.overlaps_with_gap(&b, self.gap))
    }

    fn find_free_box(&self, raw_x: i32, raw_y: i32, w: u32, h: u32) -> Option<PxBox> {
        if w == 0 || h == 0 || w > self.vp_right || h > self.vp_bottom.saturating_sub(self.vp_top) {
            return None;
        }
        let max_x = self.vp_right.saturating_sub(w) as i32;
        let max_y = self.vp_bottom.saturating_sub(h) as i32;
        let base_x = raw_x.clamp(self.vp_left as i32, max_x);
        let base_y = raw_y.clamp(self.vp_top as i32, max_y);
        let step_x = (w + self.gap) as i32;
        let step_y = (h + self.gap) as i32;

        ring_offsets(4).find_map(|(dc, dr)| {
            let x = base_x + dc * step_x;
            let y = base_y + dr * step_y;
            if x < self.vp_left as i32 || y < self.vp_top as i32 {
                return None;
            }
            let cand = PxBox {
                x: x as u32,
                y: y as u32,
                w,
                h,
            };
            self.fits(cand).then_some(cand)
        })
    }

    fn occupy(&mut self, b: PxBox) {
        self.placed.push(b);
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
    let cw = grid.cell_w.max(1) as u32;
    let ch = grid.cell_h.max(1) as u32;
    let px_scale = effective_badge_scale(grid.cell_w, grid.cell_h, grid.hint_scale);
    let mut alloc = PxAllocator::new(grid, px_scale);

    for &idx in indices {
        let t = &mut targets[idx];
        let label_len = t.label.chars().count();
        if label_len == 0 {
            t.visible = false;
            continue;
        }
        let (bw, bh) = badge_dims(label_len, px_scale);
        let raw_x = (t.anchor_x * grid.scale).round() as i32;
        let raw_y =
            alloc.vp_top as i32 + (t.anchor_y * grid.scale).round() as i32 - (bh as i32) / 2;

        if let Some(b) = alloc.find_free_box(raw_x, raw_y, bw, bh) {
            alloc.occupy(b);
            t.px_x = b.x;
            t.px_y = b.y;
            t.px_w = b.w;
            t.px_h = b.h;
            t.col = (b.x / cw) as u16;
            t.row = (b.y / ch) as u16;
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
    pub left: f64,
    pub cy: f64,
    pub char_w: f64,
    pub rights: Vec<f64>,
}

impl JumpWord {
    fn prefix_right(&self, q_chars: usize) -> f64 {
        if q_chars > 0 && q_chars <= self.rights.len() {
            self.rights[q_chars - 1]
        } else if !self.rights.is_empty() && q_chars > self.rights.len() {
            self.rights[self.rights.len() - 1]
                + ((q_chars - self.rights.len()) as f64) * self.char_w
        } else {
            self.left + (q_chars as f64) * self.char_w
        }
    }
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
                                left: left as f64,
                                cy: top as f64,
                                char_w: 8.0,
                                rights: Vec::new(),
                            });
                        }
                        let text = w.get("text")?.as_str()?.to_lowercase();
                        let wl = w
                            .get("left")
                            .and_then(|n| n.as_f64())
                            .unwrap_or(left as f64);
                        let wt = w.get("top").and_then(|n| n.as_f64()).unwrap_or(top as f64);
                        let cy = w.get("cy").and_then(|n| n.as_f64()).unwrap_or(wt);
                        let char_w = w
                            .get("charW")
                            .and_then(|n| n.as_f64())
                            .filter(|&cw| cw.is_finite() && cw > 0.0)
                            .unwrap_or(8.0);
                        let rights: Vec<f64> = w
                            .get("rights")
                            .and_then(|v| v.as_array())
                            .map(|rs| rs.iter().filter_map(|n| n.as_f64()).collect())
                            .unwrap_or_default();
                        Some(JumpWord {
                            text,
                            left: wl,
                            cy,
                            char_w,
                            rights,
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
                anchor_x: left as f64,
                anchor_y: y as f64,
                editable,
                href,
                priority,
                col: 0,
                row: 0,
                px_x: 0,
                px_y: 0,
                px_w: 0,
                px_h: 0,
                visible: false,
            },
            words,
        });
    }
    (out, scroll_x, scroll_y)
}

pub enum PrefixJumpMatch {
    NoMatches,
    Single(usize),
    Hints(Vec<(usize, char)>),
    TooMany,
}

/// Shared conflict-free 1-char prefix-jump resolver used by both the HTML view
/// and the native Text Reader.
///
/// For each candidate index `i` in `0..count`, `words_at(i)` returns its
/// lowercase word tokens and `priority_at(i)` returns its tie-break priority
/// (higher sorts first).
pub fn resolve_prefix_jump<F, P>(
    count: usize,
    query: &str,
    words_at: F,
    priority_at: P,
) -> PrefixJumpMatch
where
    F: Fn(usize) -> Vec<String>,
    P: Fn(usize) -> i32,
{
    let q = query.to_lowercase();
    if q.is_empty() {
        return PrefixJumpMatch::TooMany;
    }
    let mut matching: Vec<(usize, Vec<String>)> = (0..count)
        .filter_map(|i| {
            let words = words_at(i);
            words
                .iter()
                .any(|w| w.starts_with(&q))
                .then_some((i, words))
        })
        .collect();
    if matching.is_empty() {
        return PrefixJumpMatch::NoMatches;
    }
    if matching.len() == 1 {
        return PrefixJumpMatch::Single(matching[0].0);
    }

    let mut successors: HashSet<char> = HashSet::new();
    for (_, words) in &matching {
        for w in words {
            if let Some(rest) = w.strip_prefix(&q) {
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
        return PrefixJumpMatch::TooMany;
    }

    matching.sort_by_key(|(i, _)| std::cmp::Reverse(priority_at(*i)));
    let pairs = matching
        .into_iter()
        .zip(available)
        .map(|((i, _), key)| (i, key))
        .collect();
    PrefixJumpMatch::Hints(pairs)
}

pub fn compute_jump_hints(
    candidates: &[JumpCandidate],
    query: &str,
    scroll_x: i32,
    scroll_y: i32,
    grid: GridMetrics,
) -> JumpMatchResult {
    let q = query.to_lowercase();
    match resolve_prefix_jump(
        candidates.len(),
        &q,
        |i| candidates[i].words.iter().map(|w| w.text.clone()).collect(),
        |i| candidates[i].target.priority,
    ) {
        PrefixJumpMatch::NoMatches => JumpMatchResult::NoMatches,
        PrefixJumpMatch::Single(idx) => JumpMatchResult::Single(candidates[idx].target.clone()),
        PrefixJumpMatch::TooMany => JumpMatchResult::TooMany,
        PrefixJumpMatch::Hints(pairs) => {
            let q_chars = q.chars().count();
            let mut targets: Vec<HintTarget> = pairs
                .into_iter()
                .map(|(idx, key)| {
                    let c = &candidates[idx];
                    let mut t = c.target.clone();
                    if let Some(w) = c.words.iter().find(|w| w.text.starts_with(&q)) {
                        let pr = w.prefix_right(q_chars);
                        t.anchor_x = pr;
                        t.anchor_y = w.cy;
                        t.left = pr.round() as i32;
                        t.top = w.cy.round() as i32;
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
                alphabet: HINT_ALPHABET.to_vec(),
                grid,
            })
        }
    }
}
