use std::time::Instant;

use crate::term::graphics::{self, ImageSpec, PlaceRect, TempFrameDir, PAGE_BASE_Z};

const MAX_PLACEMENTS: usize = 96;
const MAX_TERMINAL_BYTES: usize = 200 * 1024 * 1024;
const MAX_Z: i32 = -1_100_000_000;

#[derive(Debug, Clone)]
struct LiveImage {
    id: u32,
    bytes: usize,
    y_offset: i32,
}

#[derive(Debug, Clone)]
struct PlacedRect {
    image_id: u32,
    placement_id: u32,
    x: u32,
    y: i32,
    w: u32,
    h: u32,
    src_x: u32,
    src_y: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrollRegion {
    pub x: u32,
    pub w: u32,
    pub dy: i32,
}

pub struct FrameView<'a> {
    pub rgb: &'a [u8],
    pub png_bytes: Option<&'a [u8]>,
    pub w: u32,
    pub h: u32,
    pub cell_w: u16,
    pub cell_h: u16,
    pub row_offset: u16,
    pub force_whole: bool,
    pub scroll_dy_hint: Option<i32>,
}

#[derive(Debug, Clone, Copy)]
pub struct UpdateStats {
    pub mode: &'static str,
    pub strips: usize,
    pub placed_count: usize,
}

pub struct Layers {
    pub width: u32,
    pub height: u32,
    prev_rgb: Vec<u8>,
    placed: Vec<PlacedRect>,
    next_image_id: u32,
    next_placement_id: u32,
    next_z: i32,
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
            placed: Vec::new(),
            next_image_id: 10,
            next_placement_id: 2,
            next_z: PAGE_BASE_Z,
            live_images: Vec::new(),
            total_bytes: 0,
            last_update: Instant::now(),
            has_deltas: false,
        }
    }

    pub fn prev_frame(&self) -> Option<(&[u8], u32, u32)> {
        if self.width > 0 && self.height > 0 && !self.prev_rgb.is_empty() {
            Some((&self.prev_rgb, self.width, self.height))
        } else {
            None
        }
    }

    pub fn reset(&mut self, out: &mut Vec<u8>) {
        for img in self.live_images.drain(..) {
            graphics::encode_delete_image(out, img.id);
        }
        self.width = 0;
        self.height = 0;
        self.prev_rgb.clear();
        self.placed.clear();
        self.next_z = PAGE_BASE_Z;
        self.total_bytes = 0;
        self.has_deltas = false;
    }

    pub fn update(
        &mut self,
        view: &FrameView<'_>,
        temp_dir: &mut Option<TempFrameDir>,
        out: &mut Vec<u8>,
    ) -> UpdateStats {
        self.last_update = Instant::now();

        let size_changed = self.placed.is_empty()
            || self.width != view.w
            || self.height != view.h
            || self.prev_rgb.len() != view.rgb.len();
        if view.force_whole || size_changed {
            let mode = self.emit_whole(view, temp_dir, out);
            return UpdateStats {
                mode,
                strips: 0,
                placed_count: self.placed.len(),
            };
        }

        if self.prev_rgb == view.rgb {
            return UpdateStats {
                mode: "noop",
                strips: 0,
                placed_count: self.placed.len(),
            };
        }

        let regions = self.find_scroll_regions(view);
        let exposed = if regions.iter().any(|r| r.dy != 0) {
            self.apply_scroll_regions(view, &regions, out)
        } else {
            None
        };

        let (changed_px, strips) =
            find_changed_strips(&self.prev_rgb, view.rgb, view.w, view.h, exposed);
        let total_px = (view.w as usize) * (view.h as usize);
        let over_half = total_px > 0 && changed_px * 2 > total_px;
        let over_limits = self.placed.len() + strips.len() > MAX_PLACEMENTS
            || self.total_bytes >= MAX_TERMINAL_BYTES
            || self.next_z + (strips.len() as i32) >= MAX_Z;
        if over_half || over_limits {
            let mode = self.emit_whole(view, temp_dir, out);
            return UpdateStats {
                mode,
                strips: 0,
                placed_count: self.placed.len(),
            };
        }

        self.emit_delta_strips(view, &strips, temp_dir, out);
        self.prev_rgb.clear();
        self.prev_rgb.extend_from_slice(view.rgb);
        UpdateStats {
            mode: if exposed.is_some() {
                "scroll_delta"
            } else {
                "delta"
            },
            strips: strips.len(),
            placed_count: self.placed.len(),
        }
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
            let view = FrameView {
                rgb: &snapshot,
                png_bytes: None,
                w: self.width,
                h: self.height,
                cell_w: 8,
                cell_h: 16,
                row_offset,
                force_whole: true,
                scroll_dy_hint: None,
            };
            self.emit_whole(&view, temp_dir, out);
            return true;
        }
        false
    }

    fn find_scroll_regions(&self, view: &FrameView<'_>) -> Vec<ScrollRegion> {
        let col_w = view.cell_w.max(1) as u32;
        if let Some(dy) = view.scroll_dy_hint {
            if dy != 0 && dy.unsigned_abs() < view.h {
                let hinted =
                    verify_scroll_hint(&self.prev_rgb, view.rgb, view.w, view.h, col_w, dy);
                if hinted.iter().any(|r| r.dy != 0) {
                    return hinted;
                }
            }
        }
        detect_scroll_regions(&self.prev_rgb, view.rgb, view.w, view.h, col_w)
    }

    fn apply_scroll_regions(
        &mut self,
        view: &FrameView<'_>,
        regions: &[ScrollRegion],
        out: &mut Vec<u8>,
    ) -> Option<(u32, u32)> {
        // Fast path: uniform vertical scroll across the whole viewport.
        let single_dy = if regions.len() == 1 && regions[0].dy != 0 {
            Some(regions[0].dy)
        } else {
            None
        };

        let dy = single_dy?;
        let overlap_h = (view.h as i32 - dy.abs()).max(0) as u32;
        if overlap_h < view.h / 4 {
            return None;
        }

        let cw = view.cell_w.max(1) as u32;
        let ch = view.cell_h.max(1) as u32;
        let old_placed = std::mem::take(&mut self.placed);
        let mut next_placed = Vec::with_capacity(old_placed.len());

        for mut p in old_placed {
            p.y -= dy;
            let vis_top = p.y.max(0);
            let vis_bot = (p.y + p.h as i32).min(view.h as i32);
            if vis_bot <= vis_top {
                out.extend_from_slice(
                    format!(
                        "\x1b_Ga=d,d=i,i={},p={},q=2;\x1b\\",
                        p.image_id, p.placement_id
                    )
                    .as_bytes(),
                );
                continue;
            }
            let clip_top = (vis_top - p.y) as u32;
            let vis_h = (vis_bot - vis_top) as u32;
            let src_y = p.src_y + clip_top;
            let dst_y = vis_top as u32;
            let z = self.alloc_z();
            graphics::encode_placement(
                out,
                p.image_id,
                p.placement_id,
                PlaceRect {
                    col: (p.x / cw) as u16,
                    row: view.row_offset + (dst_y / ch) as u16,
                    src_x: p.src_x,
                    src_y,
                    src_w: p.w,
                    src_h: vis_h,
                    offset_x: p.x % cw,
                    offset_y: dst_y % ch,
                    z,
                },
            );
            p.y = vis_top;
            p.src_y = src_y;
            p.h = vis_h;
            next_placed.push(p);
        }
        self.placed = next_placed;

        // Shift expected screen buffer in place.
        let row_bytes = (view.w * 3) as usize;
        let shift_rows = dy.unsigned_abs() as usize;
        if dy > 0 {
            self.prev_rgb.copy_within(shift_rows * row_bytes.., 0);
        } else {
            let keep = (view.h as usize - shift_rows) * row_bytes;
            self.prev_rgb.copy_within(0..keep, shift_rows * row_bytes);
        }

        let retention = (view.h as i32) * 2;
        for img in &mut self.live_images {
            img.y_offset += dy;
        }
        self.evict_out_of_retention(retention, out);
        if dy > 0 {
            Some((view.h - shift_rows as u32, view.h))
        } else {
            Some((0, shift_rows as u32))
        }
    }

    fn emit_delta_strips(
        &mut self,
        view: &FrameView<'_>,
        strips: &[(u32, u32)],
        temp_dir: &mut Option<TempFrameDir>,
        out: &mut Vec<u8>,
    ) {
        let ch = view.cell_h.max(1) as u32;
        for &(y0, y1) in strips {
            let strip_h = y1 - y0;
            let start = (y0 * view.w * 3) as usize;
            let end = (y1 * view.w * 3) as usize;
            let strip_rgb = &view.rgb[start..end];
            let id = self.alloc_image_id();
            let pid = self.alloc_placement_id();
            let z = self.alloc_z();
            graphics::encode_rgb_upload_and_place(
                out,
                strip_rgb,
                ImageSpec {
                    width: view.w,
                    height: strip_h,
                    image_id: id,
                    placement_id: pid,
                },
                PlaceRect {
                    col: 0,
                    row: view.row_offset + (y0 / ch) as u16,
                    src_x: 0,
                    src_y: 0,
                    src_w: view.w,
                    src_h: strip_h,
                    offset_x: 0,
                    offset_y: y0 % ch,
                    z,
                },
                temp_dir,
            );
            self.record_image(id, strip_rgb.len(), 0);
            self.placed.push(PlacedRect {
                image_id: id,
                placement_id: pid,
                x: 0,
                y: y0 as i32,
                w: view.w,
                h: strip_h,
                src_x: 0,
                src_y: 0,
            });
            self.has_deltas = true;
        }
    }

    fn emit_whole(
        &mut self,
        view: &FrameView<'_>,
        temp_dir: &mut Option<TempFrameDir>,
        out: &mut Vec<u8>,
    ) -> &'static str {
        for img in self.live_images.drain(..) {
            graphics::encode_delete_image(out, img.id);
        }
        self.placed.clear();
        self.total_bytes = 0;
        self.next_z = PAGE_BASE_Z;
        let id = self.alloc_image_id();
        let pid = self.alloc_placement_id();
        let z = self.alloc_z();
        let spec = ImageSpec {
            width: view.w,
            height: view.h,
            image_id: id,
            placement_id: pid,
        };
        let place = PlaceRect {
            col: 0,
            row: view.row_offset,
            src_x: 0,
            src_y: 0,
            src_w: view.w,
            src_h: view.h,
            offset_x: 0,
            offset_y: 0,
            z,
        };

        // On SSH (no local temp_dir), pass through Chrome's already-compressed PNG
        // instead of re-compressing 6-10 MB of raw RGB with miniz_oxide.
        let mode = if temp_dir.is_none() {
            if let Some(png) = view.png_bytes {
                graphics::encode_png_upload_and_place(out, png, spec, place);
                "whole_png"
            } else {
                graphics::encode_rgb_upload_and_place(out, view.rgb, spec, place, temp_dir);
                "whole_rgb"
            }
        } else {
            graphics::encode_rgb_upload_and_place(out, view.rgb, spec, place, temp_dir);
            "whole_rgb"
        };

        self.record_image(id, view.rgb.len(), 0);
        self.placed.push(PlacedRect {
            image_id: id,
            placement_id: pid,
            x: 0,
            y: 0,
            w: view.w,
            h: view.h,
            src_x: 0,
            src_y: 0,
        });
        self.width = view.w;
        self.height = view.h;
        self.prev_rgb.clear();
        self.prev_rgb.extend_from_slice(view.rgb);
        self.has_deltas = false;
        mode
    }

    fn alloc_image_id(&mut self) -> u32 {
        let id = self.next_image_id;
        self.next_image_id = self.next_image_id.wrapping_add(1).max(10);
        id
    }

    fn alloc_placement_id(&mut self) -> u32 {
        let id = self.next_placement_id;
        self.next_placement_id = self.next_placement_id.wrapping_add(1).max(2);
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
        let mut kept = Vec::with_capacity(self.live_images.len());
        for img in self.live_images.drain(..) {
            let still_placed = self.placed.iter().any(|p| p.image_id == img.id);
            if !still_placed && img.y_offset.abs() > max_offset {
                graphics::encode_delete_image(out, img.id);
                self.total_bytes = self.total_bytes.saturating_sub(img.bytes);
            } else {
                kept.push(img);
            }
        }
        self.live_images = kept;
    }
}

fn verify_scroll_hint(
    prev: &[u8],
    curr: &[u8],
    w: u32,
    h: u32,
    col_w: u32,
    dy: i32,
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
    let col_step = (num_cols / 16).max(1);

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
                if prev[s0..s0 + len] == curr[d0..d0 + len] {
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
    let col_step = (num_cols / 16).max(4);
    let mut shifts = Vec::with_capacity(num_cols as usize);

    for ci in 0..num_cols {
        let dy = if ci % col_step == 0 {
            let x0 = ci * col_w;
            let cw = col_w.min(w - x0);
            detect_column_shift(prev, curr, w, h, x0, cw)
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

fn detect_column_shift(prev: &[u8], curr: &[u8], w: u32, h: u32, x0: u32, cw: u32) -> i32 {
    let mut prev_hashes: Vec<(u64, u32)> = (0..h)
        .map(|y| (hash_row_slice(prev, w, y, x0, cw), y))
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
        let hash = hash_row_slice(curr, w, y, x0, cw);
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

fn hash_row_slice(rgb: &[u8], w: u32, y: u32, x0: u32, cw: u32) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let start = ((y * w + x0) * 3) as usize;
    let end = start + (cw * 3) as usize;
    let slice = &rgb[start..end];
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

fn find_changed_strips(
    prev: &[u8],
    curr: &[u8],
    w: u32,
    h: u32,
    exposed: Option<(u32, u32)>,
) -> (usize, Vec<(u32, u32)>) {
    let row_bytes = (w * 3) as usize;
    let mut changed_px = 0usize;
    let mut strips = Vec::new();
    let mut in_strip: Option<u32> = None;

    for y in 0..h {
        let off = (y as usize) * row_bytes;
        let in_exposed = exposed.is_some_and(|(e0, e1)| y >= e0 && y < e1);
        if in_exposed || prev[off..off + row_bytes] != curr[off..off + row_bytes] {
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
                    rgb[idx] = 20;
                    rgb[idx + 1] = ((y * 7) % 250) as u8;
                    rgb[idx + 2] = 180;
                } else {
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

        let v1 = FrameView {
            rgb: &f1,
            png_bytes: None,
            w,
            h,
            cell_w: 8,
            cell_h: 16,
            row_offset: 0,
            force_whole: false,
            scroll_dy_hint: None,
        };
        layers.update(&v1, &mut temp, &mut out);
        assert!(!out.is_empty());

        out.clear();
        layers.update(&v1, &mut temp, &mut out);
        assert!(out.is_empty(), "identical frame should emit no bytes");

        let mut f2 = f1.clone();
        for b in &mut f2[0..(w * 2 * 3) as usize] {
            *b = 255;
        }
        let v2 = FrameView { rgb: &f2, ..v1 };
        layers.update(&v2, &mut temp, &mut out);
        let s = String::from_utf8_lossy(&out);
        assert!(s.contains("v=2,"), "expected 2-row delta strip, got {s}");
    }

    #[test]
    fn consecutive_scrolls_use_deltas_and_stay_fast() {
        let w = 640;
        let h = 480;
        let mut layers = Layers::new();
        let mut temp = None;
        let mut out = Vec::new();

        let f0 = make_pattern_frame(w, h, 0, 0);
        layers.update(
            &FrameView {
                rgb: &f0,
                png_bytes: None,
                w,
                h,
                cell_w: 8,
                cell_h: 16,
                row_offset: 1,
                force_whole: false,
                scroll_dy_hint: None,
            },
            &mut temp,
            &mut out,
        );

        let start = Instant::now();
        for step in 1..=10u32 {
            let f = make_pattern_frame(w, h, step * 40, 0);
            out.clear();
            layers.update(
                &FrameView {
                    rgb: &f,
                    png_bytes: None,
                    w,
                    h,
                    cell_w: 8,
                    cell_h: 16,
                    row_offset: 1,
                    force_whole: false,
                    scroll_dy_hint: Some(40),
                },
                &mut temp,
                &mut out,
            );
            let s = String::from_utf8_lossy(&out);
            assert!(
                s.contains("a=p,"),
                "step {step} should re-place shifted image instead of whole-frame upload"
            );
            assert!(
                s.contains("v=40,"),
                "step {step} should upload only 40px delta strip"
            );
        }
        assert!(
            start.elapsed().as_millis() < 500,
            "10 scrolls took {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn compacts_past_96_placements() {
        let w = 32;
        let h = 64;
        let mut layers = Layers::new();
        let mut temp = None;
        let mut out = Vec::new();
        let base = make_pattern_frame(w, h, 0, 0);
        layers.update(
            &FrameView {
                rgb: &base,
                png_bytes: None,
                w,
                h,
                cell_w: 8,
                cell_h: 16,
                row_offset: 0,
                force_whole: false,
                scroll_dy_hint: None,
            },
            &mut temp,
            &mut out,
        );

        let mut cur = base;
        for step in 0..100u8 {
            cur[0] = step;
            out.clear();
            layers.update(
                &FrameView {
                    rgb: &cur,
                    png_bytes: None,
                    w,
                    h,
                    cell_w: 8,
                    cell_h: 16,
                    row_offset: 0,
                    force_whole: false,
                    scroll_dy_hint: None,
                },
                &mut temp,
                &mut out,
            );
        }
        assert!(layers.placed.len() <= MAX_PLACEMENTS);
    }

    #[test]
    fn scroll_marks_exposed_uniform_rows_dirty() {
        let w = 128;
        let h = 128;
        let mut f1 = vec![0xf6u8; (w * h * 3) as usize];
        // Put a distinct bar at y=40..44 in f1, shifted to y=8..12 in f2 (dy=32).
        for y in 40..44 {
            for x in 0..w {
                let idx = ((y * w + x) * 3) as usize;
                f1[idx] = 20;
                f1[idx + 1] = 80;
                f1[idx + 2] = 200;
            }
        }
        let mut f2 = vec![0xf6u8; (w * h * 3) as usize];
        for y in 8..12 {
            for x in 0..w {
                let idx = ((y * w + x) * 3) as usize;
                f2[idx] = 20;
                f2[idx + 1] = 80;
                f2[idx + 2] = 200;
            }
        }
        let mut layers = Layers::new();
        let mut temp = None;
        let mut out = Vec::new();
        layers.update(
            &FrameView {
                rgb: &f1,
                png_bytes: None,
                w,
                h,
                cell_w: 8,
                cell_h: 16,
                row_offset: 1,
                force_whole: false,
                scroll_dy_hint: None,
            },
            &mut temp,
            &mut out,
        );
        out.clear();
        let stats = layers.update(
            &FrameView {
                rgb: &f2,
                png_bytes: None,
                w,
                h,
                cell_w: 8,
                cell_h: 16,
                row_offset: 1,
                force_whole: false,
                scroll_dy_hint: Some(32),
            },
            &mut temp,
            &mut out,
        );
        assert_eq!(stats.mode, "scroll_delta");
        assert_eq!(stats.strips, 1);
        assert!(String::from_utf8_lossy(&out).contains("v=32,"));
    }
}
