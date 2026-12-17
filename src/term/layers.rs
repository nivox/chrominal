use std::collections::HashMap;
use std::time::Instant;

use crate::term::graphics::{self, TempFrameDir, PAGE_BASE_Z};

const MAX_PLACEMENTS: usize = 96;
const MAX_TERMINAL_BYTES: usize = 200 * 1024 * 1024;
const MAX_Z: i32 = -1_100_000_000;

#[derive(Debug, Clone)]
struct LiveImage {
    id: u32,
    bytes: usize,
    y_offset: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrollRegion {
    pub x: u32,
    pub w: u32,
    pub dy: i32,
}

pub struct Layers {
    pub width: u32,
    pub height: u32,
    prev_rgb: Vec<u8>,
    base_image_id: Option<u32>,
    next_image_id: u32,
    next_z: i32,
    placements_count: usize,
    live_images: Vec<LiveImage>,
    total_bytes: usize,
    last_update: Instant,
    has_deltas: bool,
}

impl Layers {
    pub fn new() -> Self {
        Self {
            width: 0,
            height: 0,
            prev_rgb: Vec::new(),
            base_image_id: None,
            next_image_id: 10,
            next_z: PAGE_BASE_Z,
            placements_count: 0,
            live_images: Vec::new(),
            total_bytes: 0,
            last_update: Instant::now(),
            has_deltas: false,
        }
    }

    pub fn reset(&mut self, out: &mut Vec<u8>) {
        if !self.live_images.is_empty() {
            graphics::encode_delete_all(out);
        }
        self.width = 0;
        self.height = 0;
        self.prev_rgb.clear();
        self.base_image_id = None;
        self.next_z = PAGE_BASE_Z;
        self.placements_count = 0;
        self.live_images.clear();
        self.total_bytes = 0;
        self.has_deltas = false;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        rgb: &[u8],
        w: u32,
        h: u32,
        cell_w: u16,
        cell_h: u16,
        row_offset: u16,
        force_whole: bool,
        temp_dir: &mut Option<TempFrameDir>,
        out: &mut Vec<u8>,
    ) {
        self.last_update = Instant::now();

        if force_whole
            || self.base_image_id.is_none()
            || self.width != w
            || self.height != h
            || self.prev_rgb.len() != rgb.len()
        {
            self.emit_whole(rgb, w, h, row_offset, temp_dir, out);
            return;
        }

        if self.prev_rgb == rgb {
            return;
        }

        // Detect column-wise vertical scroll shifts.
        let regions = detect_scroll_regions(&self.prev_rgb, rgb, w, h, cell_w.max(1) as u32);
        let has_scroll = regions.iter().any(|r| r.dy != 0);

        if has_scroll && !self.has_deltas {
            if let Some(base_id) = self.base_image_id {
                let mut shifted_prev = self.prev_rgb.clone();
                let mut pid = 2u32;
                let mut re_placed = false;
                for reg in &regions {
                    if reg.dy == 0 {
                        continue;
                    }
                    let dy = reg.dy;
                    let overlap_h = (h as i32 - dy.abs()).max(0) as u32;
                    if overlap_h < h / 4 {
                        continue;
                    }
                    let (src_y, dst_y) = if dy > 0 {
                        (dy as u32, 0u32)
                    } else {
                        (0u32, (-dy) as u32)
                    };
                    let col = (reg.x / cell_w.max(1) as u32) as u16;
                    let ox = reg.x % cell_w.max(1) as u32;
                    let row = row_offset + (dst_y / cell_h.max(1) as u32) as u16;
                    let oy = dst_y % cell_h.max(1) as u32;
                    let z = self.alloc_z();
                    graphics::encode_placement(
                        out, base_id, pid, col, row, reg.x, src_y, reg.w, overlap_h, ox, oy, z,
                    );
                    pid += 1;
                    self.placements_count += 1;
                    re_placed = true;

                    // Update expected screen buffer for this shifted region.
                    for y in 0..overlap_h {
                        let sy = src_y + y;
                        let dy_row = dst_y + y;
                        let s0 = ((sy * w + reg.x) * 3) as usize;
                        let d0 = ((dy_row * w + reg.x) * 3) as usize;
                        let len = (reg.w * 3) as usize;
                        shifted_prev[d0..d0 + len].copy_from_slice(&self.prev_rgb[s0..s0 + len]);
                    }
                }
                if re_placed {
                    self.prev_rgb = shifted_prev;
                    // Retain up to 2 pages off-screen; evict older images beyond 2*h.
                    let retention = (h as i32) * 2;
                    for img in &mut self.live_images {
                        img.y_offset += regions.iter().map(|r| r.dy).max().unwrap_or(0);
                    }
                    self.evict_out_of_retention(retention, out);
                }
            }
        }

        // Compute changed horizontal strips.
        let (changed_px, strips) = find_changed_strips(&self.prev_rgb, rgb, w, h);
        let total_px = (w as usize) * (h as usize);
        if total_px > 0 && changed_px * 2 > total_px {
            self.emit_whole(rgb, w, h, row_offset, temp_dir, out);
            return;
        }

        if self.placements_count + strips.len() > MAX_PLACEMENTS
            || self.total_bytes >= MAX_TERMINAL_BYTES
            || self.next_z + (strips.len() as i32) >= MAX_Z
        {
            self.emit_whole(rgb, w, h, row_offset, temp_dir, out);
            return;
        }

        for (y0, y1) in strips {
            let strip_h = y1 - y0;
            let start = (y0 * w * 3) as usize;
            let end = (y1 * w * 3) as usize;
            let strip_rgb = &rgb[start..end];
            let id = self.alloc_image_id();
            let z = self.alloc_z();
            let row = row_offset + (y0 / cell_h.max(1) as u32) as u16;
            let oy = y0 % cell_h.max(1) as u32;
            graphics::encode_rgb_upload_and_place(
                out, strip_rgb, w, strip_h, id, 1, 0, row, 0, oy, z, temp_dir,
            );
            self.record_image(id, strip_rgb.len(), 0);
            self.placements_count += 1;
            self.has_deltas = true;
        }

        self.prev_rgb.clear();
        self.prev_rgb.extend_from_slice(rgb);
    }

    pub fn maybe_idle_flatten(
        &mut self,
        row_offset: u16,
        temp_dir: &mut Option<TempFrameDir>,
        out: &mut Vec<u8>,
    ) -> bool {
        if self.has_deltas
            && !self.prev_rgb.is_empty()
            && self.last_update.elapsed().as_millis() >= 1000
        {
            let snapshot = self.prev_rgb.clone();
            let w = self.width;
            let h = self.height;
            self.emit_whole(&snapshot, w, h, row_offset, temp_dir, out);
            return true;
        }
        false
    }

    fn emit_whole(
        &mut self,
        rgb: &[u8],
        w: u32,
        h: u32,
        row_offset: u16,
        temp_dir: &mut Option<TempFrameDir>,
        out: &mut Vec<u8>,
    ) {
        if !self.live_images.is_empty() {
            graphics::encode_delete_all(out);
            self.live_images.clear();
            self.total_bytes = 0;
        }
        self.next_z = PAGE_BASE_Z;
        let id = self.alloc_image_id();
        let z = self.alloc_z();
        graphics::encode_rgb_upload_and_place(
            out, rgb, w, h, id, 1, 0, row_offset, 0, 0, z, temp_dir,
        );
        self.record_image(id, rgb.len(), 0);
        self.base_image_id = Some(id);
        self.placements_count = 1;
        self.width = w;
        self.height = h;
        self.prev_rgb.clear();
        self.prev_rgb.extend_from_slice(rgb);
        self.has_deltas = false;
    }

    fn alloc_image_id(&mut self) -> u32 {
        let id = self.next_image_id;
        self.next_image_id = self.next_image_id.wrapping_add(1).max(10);
        id
    }

    fn alloc_z(&mut self) -> i32 {
        let z = self.next_z;
        self.next_z += 1;
        z
    }

    fn record_image(&mut self, id: u32, bytes: usize, y_offset: i32) {
        self.total_bytes += bytes;
        self.live_images.push(LiveImage {
            id,
            bytes,
            y_offset,
        });
    }

    fn evict_out_of_retention(&mut self, max_offset: i32, out: &mut Vec<u8>) {
        let base_id = self.base_image_id;
        let mut kept = Vec::with_capacity(self.live_images.len());
        for img in self.live_images.drain(..) {
            if Some(img.id) != base_id && img.y_offset.abs() > max_offset {
                graphics::encode_delete_image(out, img.id);
                self.total_bytes = self.total_bytes.saturating_sub(img.bytes);
            } else {
                kept.push(img);
            }
        }
        self.live_images = kept;
    }
}

pub fn detect_scroll_regions(
    prev: &[u8],
    curr: &[u8],
    w: u32,
    h: u32,
    col_w: u32,
) -> Vec<ScrollRegion> {
    if w == 0 || h < 8 || col_w == 0 {
        return Vec::new();
    }
    let num_cols = w.div_ceil(col_w);
    let mut shifts = Vec::with_capacity(num_cols as usize);

    for ci in 0..num_cols {
        let x0 = ci * col_w;
        let cw = col_w.min(w - x0);
        // Sample 1 in 4 columns to keep detection fast; interpolate with neighbor.
        let dy = if ci % 4 == 0 {
            detect_column_shift(prev, curr, w, h, x0, cw)
        } else {
            shifts.last().copied().unwrap_or(0)
        };
        shifts.push(dy);
    }

    let mut regions: Vec<ScrollRegion> = Vec::new();
    for (ci, dy) in shifts.into_iter().enumerate() {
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

fn detect_column_shift(prev: &[u8], curr: &[u8], w: u32, h: u32, x0: u32, cw: u32) -> i32 {
    let mut prev_hashes: HashMap<u64, Option<u32>> = HashMap::with_capacity(h as usize);
    for y in 0..h {
        let hash = hash_row_slice(prev, w, y, x0, cw);
        prev_hashes
            .entry(hash)
            .and_modify(|v| *v = None)
            .or_insert(Some(y));
    }

    let mut votes: HashMap<i32, u32> = HashMap::new();
    for y in 0..h {
        let hash = hash_row_slice(curr, w, y, x0, cw);
        if let Some(Some(old_y)) = prev_hashes.get(&hash) {
            let dy = (*old_y as i32) - (y as i32);
            *votes.entry(dy).or_insert(0) += 1;
        }
    }

    let (best_dy, best_votes) = votes
        .into_iter()
        .max_by_key(|&(_, count)| count)
        .unwrap_or((0, 0));
    if best_votes >= (h / 6).max(4) {
        best_dy
    } else {
        0
    }
}

fn hash_row_slice(rgb: &[u8], w: u32, y: u32, x0: u32, cw: u32) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let start = ((y * w + x0) * 3) as usize;
    let end = start + (cw * 3) as usize;
    for &b in &rgb[start..end] {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn find_changed_strips(prev: &[u8], curr: &[u8], w: u32, h: u32) -> (usize, Vec<(u32, u32)>) {
    let row_bytes = (w * 3) as usize;
    let mut changed_px = 0usize;
    let mut strips = Vec::new();
    let mut in_strip: Option<u32> = None;

    for y in 0..h {
        let off = (y as usize) * row_bytes;
        let a = &prev[off..off + row_bytes];
        let b = &curr[off..off + row_bytes];
        if a != b {
            changed_px += w as usize;
            if in_strip.is_none() {
                in_strip = Some(y);
            }
        } else if let Some(y0) = in_strip.take() {
            strips.push((y0, y));
        }
    }
    if let Some(y0) = in_strip {
        strips.push((y0, h));
    }
    (changed_px, strips)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_pattern_frame(w: u32, h: u32, scroll_y: u32, sidebar_w: u32) -> Vec<u8> {
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 3) as usize;
                if x < sidebar_w {
                    // Fixed sidebar
                    rgb[idx] = 20;
                    rgb[idx + 1] = ((y * 7) % 250) as u8;
                    rgb[idx + 2] = 180;
                } else {
                    // Scrolling body with unique rows
                    let wy = y + scroll_y;
                    rgb[idx] = ((wy * 13) % 251) as u8;
                    rgb[idx + 1] = ((wy * 29 + x) % 251) as u8;
                    rgb[idx + 2] = ((wy * 47) % 251) as u8;
                }
            }
        }
        rgb
    }

    #[test]
    fn detects_fixed_sidebar_and_scrolling_body() {
        let w = 160;
        let h = 120;
        let f1 = make_pattern_frame(w, h, 0, 40);
        let f2 = make_pattern_frame(w, h, 24, 40);
        let regions = detect_scroll_regions(&f1, &f2, w, h, 8);
        assert!(regions.iter().any(|r| r.x == 0 && r.dy == 0));
        assert!(regions.iter().any(|r| r.x >= 32 && r.dy == 24));
    }

    #[test]
    fn identical_frame_is_noop_and_small_delta_emits_strip() {
        let w = 64;
        let h = 64;
        let f1 = make_pattern_frame(w, h, 0, 0);
        let mut layers = Layers::new();
        let mut out = Vec::new();
        let mut temp = None;

        layers.update(&f1, w, h, 8, 16, 0, false, &mut temp, &mut out);
        assert!(!out.is_empty());

        out.clear();
        layers.update(&f1, w, h, 8, 16, 0, false, &mut temp, &mut out);
        assert!(out.is_empty(), "identical frame should emit no bytes");

        let mut f2 = f1.clone();
        // Change 2 rows
        for b in &mut f2[0..(w * 2 * 3) as usize] {
            *b = 255;
        }
        layers.update(&f2, w, h, 8, 16, 0, false, &mut temp, &mut out);
        let s = String::from_utf8_lossy(&out);
        assert!(s.contains("v=2,"), "expected 2-row delta strip, got {s}");
    }

    #[test]
    fn compacts_past_96_placements() {
        let w = 32;
        let h = 64;
        let mut layers = Layers::new();
        let mut temp = None;
        let mut out = Vec::new();
        let base = make_pattern_frame(w, h, 0, 0);
        layers.update(&base, w, h, 8, 16, 0, false, &mut temp, &mut out);

        let mut cur = base;
        for step in 0..100u8 {
            cur[0] = step;
            out.clear();
            layers.update(&cur, w, h, 8, 16, 0, false, &mut temp, &mut out);
        }
        assert!(layers.placements_count <= MAX_PLACEMENTS);
    }
}
