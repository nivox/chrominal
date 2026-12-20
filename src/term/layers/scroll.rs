use super::diff::slices_within_tol;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrollRegion {
    pub x: u32,
    pub w: u32,
    pub dy: i32,
}

pub(super) fn dominant_scroll_band(
    regions: &[ScrollRegion],
    total_w: u32,
) -> Option<(u32, u32, i32)> {
    let best = regions.iter().filter(|r| r.dy != 0).max_by_key(|r| r.w)?;
    if best.w * 3 >= total_w {
        Some((best.x, best.x + best.w, best.dy))
    } else {
        None
    }
}

pub(super) fn shift_prev_rgb_band(
    prev_rgb: &mut [u8],
    w: u32,
    h: u32,
    sx0: u32,
    sx1: u32,
    dy: i32,
) {
    let row_bytes = (w * 3) as usize;
    let shift_rows = dy.unsigned_abs() as usize;
    if sx0 == 0 && sx1 == w {
        if dy > 0 {
            prev_rgb.copy_within(shift_rows * row_bytes.., 0);
        } else {
            let keep = (h as usize - shift_rows) * row_bytes;
            prev_rgb.copy_within(0..keep, shift_rows * row_bytes);
        }
        return;
    }
    let x0_b = (sx0 * 3) as usize;
    let x1_b = (sx1 * 3) as usize;
    let h = h as usize;
    if dy > 0 {
        for y in 0..(h - shift_rows) {
            let src_off = (y + shift_rows) * row_bytes;
            let dst_off = y * row_bytes;
            prev_rgb.copy_within(src_off + x0_b..src_off + x1_b, dst_off + x0_b);
        }
    } else {
        for y in (shift_rows..h).rev() {
            let src_off = (y - shift_rows) * row_bytes;
            let dst_off = y * row_bytes;
            prev_rgb.copy_within(src_off + x0_b..src_off + x1_b, dst_off + x0_b);
        }
    }
}

pub(super) fn verify_scroll_hint(
    prev: &[u8],
    curr: &[u8],
    w: u32,
    h: u32,
    col_w: u32,
    dy: i32,
    tol: u8,
) -> Vec<ScrollRegion> {
    let overlap = (h as i32 - dy.abs()).max(0) as u32;
    if overlap < 16 {
        return Vec::new();
    }
    let (src_y0, dst_y0) = if dy > 0 {
        (dy as u32, 0u32)
    } else {
        (0u32, (-dy) as u32)
    };
    let step = (overlap / 24).max(1);
    let num_cols = w.div_ceil(col_w);
    let col_step = (num_cols / 32).max(1);

    let mut shifts = Vec::with_capacity(num_cols as usize);
    for ci in 0..num_cols {
        let matched = if ci % col_step == 0 {
            let x0 = ci * col_w;
            let cw = col_w.min(w - x0);
            let mut hits = 0u32;
            let mut total = 0u32;
            let mut y = 0;
            while y < overlap {
                let s0 = (((src_y0 + y) * w + x0) * 3) as usize;
                let d0 = (((dst_y0 + y) * w + x0) * 3) as usize;
                let len = (cw * 3) as usize;
                if slices_within_tol(&prev[s0..s0 + len], &curr[d0..d0 + len], tol) {
                    hits += 1;
                }
                total += 1;
                y += step;
            }
            total > 0 && hits * 4 >= total * 3
        } else {
            shifts.last().copied().unwrap_or(0) == dy
        };
        shifts.push(if matched { dy } else { 0 });
    }
    merge_column_shifts(&shifts, w, col_w)
}

#[cfg(test)]
pub fn detect_scroll_regions(
    prev: &[u8],
    curr: &[u8],
    w: u32,
    h: u32,
    col_w: u32,
) -> Vec<ScrollRegion> {
    detect_scroll_regions_tol(prev, curr, w, h, col_w, 0)
}

pub(super) fn detect_scroll_regions_tol(
    prev: &[u8],
    curr: &[u8],
    w: u32,
    h: u32,
    col_w: u32,
    tol: u8,
) -> Vec<ScrollRegion> {
    if w == 0 || h < 8 || col_w == 0 {
        return Vec::new();
    }
    let num_cols = w.div_ceil(col_w);
    let col_step = (num_cols / 16).max(4);
    let mut shifts = Vec::with_capacity(num_cols as usize);

    for ci in 0..num_cols {
        let dy = if ci % col_step == 0 {
            let x0 = ci * col_w;
            let cw = col_w.min(w - x0);
            detect_column_shift(prev, curr, w, h, x0, cw, tol)
        } else {
            shifts.last().copied().unwrap_or(0)
        };
        shifts.push(dy);
    }
    merge_column_shifts(&shifts, w, col_w)
}

fn merge_column_shifts(shifts: &[i32], w: u32, col_w: u32) -> Vec<ScrollRegion> {
    let mut regions: Vec<ScrollRegion> = Vec::new();
    for (ci, &dy) in shifts.iter().enumerate() {
        let x0 = (ci as u32) * col_w;
        let cw = col_w.min(w - x0);
        if let Some(last) = regions.last_mut() {
            if last.dy == dy {
                last.w += cw;
                continue;
            }
        }
        regions.push(ScrollRegion { x: x0, w: cw, dy });
    }
    regions
}

#[allow(clippy::too_many_arguments)]
fn detect_column_shift(prev: &[u8], curr: &[u8], w: u32, h: u32, x0: u32, cw: u32, tol: u8) -> i32 {
    let mut prev_hashes: Vec<(u64, u32)> = (0..h)
        .map(|y| (hash_row_slice(prev, w, y, x0, cw, tol), y))
        .collect();
    prev_hashes.sort_unstable_by_key(|&(hash, _)| hash);

    // Keep only unique hashes in prev.
    let mut unique: Vec<(u64, u32)> = Vec::with_capacity(h as usize);
    let mut i = 0;
    while i < prev_hashes.len() {
        let mut j = i + 1;
        while j < prev_hashes.len() && prev_hashes[j].0 == prev_hashes[i].0 {
            j += 1;
        }
        if j == i + 1 {
            unique.push(prev_hashes[i]);
        }
        i = j;
    }

    let mut deltas: Vec<i32> = Vec::new();
    for y in 0..h {
        let hash = hash_row_slice(curr, w, y, x0, cw, tol);
        if let Ok(idx) = unique.binary_search_by_key(&hash, |&(h, _)| h) {
            deltas.push(unique[idx].1 as i32 - y as i32);
        }
    }
    if deltas.is_empty() {
        return 0;
    }
    deltas.sort_unstable();

    let mut best_dy = 0i32;
    let mut best_votes = 0u32;
    let mut k = 0;
    while k < deltas.len() {
        let mut m = k + 1;
        while m < deltas.len() && deltas[m] == deltas[k] {
            m += 1;
        }
        let votes = (m - k) as u32;
        if votes > best_votes {
            best_votes = votes;
            best_dy = deltas[k];
        }
        k = m;
    }

    if best_votes >= (h / 6).max(4) {
        best_dy
    } else {
        0
    }
}

fn hash_row_slice(rgb: &[u8], w: u32, y: u32, x0: u32, cw: u32, tol: u8) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let start = ((y * w + x0) * 3) as usize;
    let end = start + (cw * 3) as usize;
    let slice = &rgb[start..end];
    if tol > 0 {
        for &b in slice {
            h ^= (b >> 3) as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        return h;
    }
    let mut i = 0;
    while i + 8 <= slice.len() {
        let word = u64::from_ne_bytes(slice[i..i + 8].try_into().unwrap());
        h ^= word;
        h = h.wrapping_mul(0x100000001b3);
        i += 8;
    }
    while i < slice.len() {
        h ^= slice[i] as u64;
        h = h.wrapping_mul(0x100000001b3);
        i += 1;
    }
    h
}
