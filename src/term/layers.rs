use std::time::Instant;

use crate::term::graphics::{self, ImageSpec, LocalTransfer, PlaceRect, PAGE_BASE_Z};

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
    z: i32,
    is_lossy: bool,
}

#[derive(Debug, Clone, Copy)]
struct ExposedBand {
    x0: u32,
    x1: u32,
    y0: u32,
    y1: u32,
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
    pub detect_scroll: bool,
    pub diff_tolerance: u8,
    pub target_cells: Option<(u16, u16)>,
    pub scroll_dy_hint: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChangedRect {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct UpdateStats {
    pub mode: &'static str,
    pub strips: usize,
    pub placed_count: usize,
    pub changed_px: usize,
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
    last_target_cells: Option<(u16, u16)>,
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
            last_target_cells: None,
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
        graphics::encode_delete_all(out);
        self.live_images.clear();
        self.width = 0;
        self.height = 0;
        self.prev_rgb.clear();
        self.placed.clear();
        self.next_z = PAGE_BASE_Z;
        self.total_bytes = 0;
        self.has_deltas = false;
        self.last_target_cells = None;
    }

    pub fn update(
        &mut self,
        view: &FrameView<'_>,
        local_tx: &mut LocalTransfer,
        out: &mut Vec<u8>,
    ) -> UpdateStats {
        self.last_update = Instant::now();
        let target_changed = self.last_target_cells != view.target_cells;
        self.last_target_cells = view.target_cells;

        let size_changed = self.placed.is_empty()
            || self.width != view.w
            || self.height != view.h
            || self.prev_rgb.len() != view.rgb.len()
            || target_changed;
        if view.force_whole || size_changed {
            let mode = self.emit_whole(view, local_tx, out);
            return UpdateStats {
                mode,
                strips: 0,
                placed_count: self.placed.len(),
                changed_px: (view.w as usize) * (view.h as usize),
            };
        }

        let is_lossy = view.diff_tolerance > 0;
        let eff_tol = if view.diff_tolerance >= 8 && self.placed.iter().any(|p| !p.is_lossy) {
            18
        } else {
            view.diff_tolerance
        };

        if self.prev_rgb == view.rgb {
            return UpdateStats {
                mode: "noop",
                strips: 0,
                placed_count: self.placed.len(),
                changed_px: 0,
            };
        }

        let regions = if view.detect_scroll && view.target_cells.is_none() {
            self.find_scroll_regions(view, eff_tol)
        } else {
            Vec::new()
        };
        let exposed = if regions.iter().any(|r| r.dy != 0) {
            self.apply_scroll_regions(view, &regions, out)
        } else {
            None
        };

        let (changed_px, rects) =
            find_changed_rects(&self.prev_rgb, view.rgb, view.w, view.h, exposed, eff_tol);
        if rects.is_empty() && exposed.is_none() {
            return UpdateStats {
                mode: "noop",
                strips: 0,
                placed_count: self.placed.len(),
                changed_px: 0,
            };
        }
        let total_px = (view.w as usize) * (view.h as usize);
        let over_half = total_px > 0 && changed_px * 2 > total_px;
        let over_limits = self.placed.len() + rects.len() > MAX_PLACEMENTS
            || self.total_bytes >= MAX_TERMINAL_BYTES
            || self.next_z + (rects.len() as i32) >= MAX_Z;
        if over_half || over_limits {
            let mode = self.emit_whole(view, local_tx, out);
            return UpdateStats {
                mode,
                strips: 0,
                placed_count: self.placed.len(),
                changed_px: total_px,
            };
        }

        self.emit_delta_rects(view, &rects, is_lossy, local_tx, out);
        // Keep prev_rgb synchronized strictly with what is on screen:
        // only update the pixels that were actually uploaded so unchanged crisp
        // PNG regions retain their exact lossless reference pixels during JPEG mode.
        copy_rects_into_prev(&mut self.prev_rgb, view.rgb, view.w, &rects);
        UpdateStats {
            mode: if exposed.is_some() {
                "scroll_delta"
            } else {
                "delta"
            },
            strips: rects.len(),
            placed_count: self.placed.len(),
            changed_px,
        }
    }

    pub fn maybe_idle_flatten(
        &mut self,
        row_offset: u16,
        local_tx: &mut LocalTransfer,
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
                detect_scroll: false,
                diff_tolerance: 0,
                target_cells: self.last_target_cells,
                scroll_dy_hint: None,
            };
            self.emit_whole(&view, local_tx, out);
            return true;
        }
        false
    }

    fn find_scroll_regions(&self, view: &FrameView<'_>, tol: u8) -> Vec<ScrollRegion> {
        let col_w = view.cell_w.max(1) as u32;
        if let Some(dy) = view.scroll_dy_hint {
            if dy != 0 && dy.unsigned_abs() < view.h {
                let hinted =
                    verify_scroll_hint(&self.prev_rgb, view.rgb, view.w, view.h, col_w, dy, tol);
                if hinted.iter().any(|r| r.dy != 0) {
                    return hinted;
                }
            }
        }
        detect_scroll_regions_tol(&self.prev_rgb, view.rgb, view.w, view.h, col_w, tol)
    }

    fn apply_scroll_regions(
        &mut self,
        view: &FrameView<'_>,
        regions: &[ScrollRegion],
        out: &mut Vec<u8>,
    ) -> Option<ExposedBand> {
        let (sx0, sx1, dy) = dominant_scroll_band(regions, view.w)?;
        let overlap_h = (view.h as i32 - dy.abs()).max(0) as u32;
        if overlap_h < view.h / 4 {
            return None;
        }

        let cw = view.cell_w.max(1) as u32;
        let ch = view.cell_h.max(1) as u32;
        let old_placed = std::mem::take(&mut self.placed);
        let mut next_placed = Vec::with_capacity(old_placed.len() + 2);

        for p in old_placed {
            let px0 = p.x;
            let px1 = p.x + p.w;

            // Completely outside the scrolling horizontal band: leave untouched!
            if px1 <= sx0 || px0 >= sx1 {
                next_placed.push(p);
                continue;
            }

            // Build horizontal pieces: optional left unshifted, center shifted, optional right unshifted.
            let mut pieces: Vec<(u32, u32, bool)> = Vec::with_capacity(3);
            if px0 < sx0 {
                pieces.push((px0, sx0, false));
            }
            let cx0 = px0.max(sx0);
            let cx1 = px1.min(sx1);
            if cx1 > cx0 {
                pieces.push((cx0, cx1, true));
            }
            if px1 > sx1 {
                pieces.push((sx1, px1, false));
            }

            let mut reused_orig_pid = false;
            for (piece_x0, piece_x1, shifted) in pieces {
                let piece_w = piece_x1 - piece_x0;
                let piece_src_x = p.src_x + (piece_x0 - px0);
                let new_y = if shifted { p.y - dy } else { p.y };
                let vis_top = new_y.max(0);
                let vis_bot = (new_y + p.h as i32).min(view.h as i32);
                if vis_bot <= vis_top {
                    continue;
                }
                let clip_top = (vis_top - new_y) as u32;
                let vis_h = (vis_bot - vis_top) as u32;
                let src_y = p.src_y + clip_top;
                let dst_y = vis_top as u32;
                let pid = if !reused_orig_pid {
                    reused_orig_pid = true;
                    p.placement_id
                } else {
                    self.alloc_placement_id()
                };
                // Preserve the original z-plane so split/shifted older placements
                // never jump above newer untouched sidebar or overlay deltas.
                let z = p.z;
                graphics::encode_placement(
                    out,
                    p.image_id,
                    pid,
                    PlaceRect {
                        col: (piece_x0 / cw) as u16,
                        row: view.row_offset + (dst_y / ch) as u16,
                        src_x: piece_src_x,
                        src_y,
                        src_w: piece_w,
                        src_h: vis_h,
                        offset_x: piece_x0 % cw,
                        offset_y: dst_y % ch,
                        dst_cols: None,
                        dst_rows: None,
                        z,
                    },
                );
                next_placed.push(PlacedRect {
                    image_id: p.image_id,
                    placement_id: pid,
                    x: piece_x0,
                    y: vis_top,
                    w: piece_w,
                    h: vis_h,
                    src_x: piece_src_x,
                    src_y,
                    z,
                    is_lossy: p.is_lossy,
                });
            }

            if !reused_orig_pid {
                out.extend_from_slice(
                    format!(
                        "\x1b_Ga=d,d=i,i={},p={},q=2;\x1b\\",
                        p.image_id, p.placement_id
                    )
                    .as_bytes(),
                );
            }
        }
        self.placed = next_placed;

        // Shift expected screen buffer in place (only within [sx0, sx1]).
        shift_prev_rgb_band(&mut self.prev_rgb, view.w, view.h, sx0, sx1, dy);

        let retention = (view.h as i32) * 2;
        for img in &mut self.live_images {
            img.y_offset += dy;
        }
        self.evict_out_of_retention(retention, out);
        let shift_rows = dy.unsigned_abs();
        let (y0, y1) = if dy > 0 {
            (view.h - shift_rows, view.h)
        } else {
            (0, shift_rows)
        };
        Some(ExposedBand {
            x0: sx0,
            x1: sx1,
            y0,
            y1,
        })
    }

    fn emit_delta_rects(
        &mut self,
        view: &FrameView<'_>,
        rects: &[ChangedRect],
        is_lossy: bool,
        local_tx: &mut LocalTransfer,
        out: &mut Vec<u8>,
    ) {
        let cw = view.cell_w.max(1) as u32;
        let ch = view.cell_h.max(1) as u32;
        let mut scratch = Vec::new();
        for &raw_rect in rects {
            let (rect, col, row, offset_x, offset_y, dst_cols, dst_rows) =
                if let Some((cols, rows)) = view.target_cells {
                    let (snapped, c0, r0, dc, dr) =
                        snap_rect_to_cells(raw_rect, view.w, view.h, cols, rows);
                    (snapped, c0, view.row_offset + r0, 0, 0, Some(dc), Some(dr))
                } else {
                    (
                        raw_rect,
                        (raw_rect.x / cw) as u16,
                        view.row_offset + (raw_rect.y / ch) as u16,
                        raw_rect.x % cw,
                        raw_rect.y % ch,
                        None,
                        None,
                    )
                };
            let rgb_slice: &[u8] = if rect.x == 0 && rect.w == view.w {
                let start = (rect.y * view.w * 3) as usize;
                let end = ((rect.y + rect.h) * view.w * 3) as usize;
                &view.rgb[start..end]
            } else {
                scratch.clear();
                scratch.reserve((rect.w * rect.h * 3) as usize);
                let row_len = (rect.w * 3) as usize;
                for y in rect.y..rect.y + rect.h {
                    let off = ((y * view.w + rect.x) * 3) as usize;
                    scratch.extend_from_slice(&view.rgb[off..off + row_len]);
                }
                &scratch
            };
            let id = self.alloc_image_id();
            let pid = self.alloc_placement_id();
            let z = self.alloc_z();
            graphics::encode_rgb_upload_and_place(
                out,
                rgb_slice,
                ImageSpec {
                    width: rect.w,
                    height: rect.h,
                    image_id: id,
                    placement_id: pid,
                },
                PlaceRect {
                    col,
                    row,
                    src_x: 0,
                    src_y: 0,
                    src_w: rect.w,
                    src_h: rect.h,
                    offset_x,
                    offset_y,
                    dst_cols,
                    dst_rows,
                    z,
                },
                local_tx,
            );
            self.evict_covered_placements(rect, out);
            self.record_image(id, rgb_slice.len(), 0);
            self.placed.push(PlacedRect {
                image_id: id,
                placement_id: pid,
                x: rect.x,
                y: rect.y as i32,
                w: rect.w,
                h: rect.h,
                src_x: 0,
                src_y: 0,
                z,
                is_lossy,
            });
            self.has_deltas = true;
        }
    }

    fn evict_covered_placements(&mut self, rect: ChangedRect, out: &mut Vec<u8>) {
        let rx0 = rect.x;
        let ry0 = rect.y as i32;
        let rx1 = rect.x + rect.w;
        let ry1 = (rect.y + rect.h) as i32;
        let mut evicted_ids: Vec<u32> = Vec::new();
        let mut kept = Vec::with_capacity(self.placed.len());
        for p in self.placed.drain(..) {
            let covered = p.x >= rx0 && p.y >= ry0 && p.x + p.w <= rx1 && p.y + p.h as i32 <= ry1;
            if covered {
                out.extend_from_slice(
                    format!(
                        "\x1b_Ga=d,d=i,i={},p={},q=2;\x1b\\",
                        p.image_id, p.placement_id
                    )
                    .as_bytes(),
                );
                if !evicted_ids.contains(&p.image_id) {
                    evicted_ids.push(p.image_id);
                }
            } else {
                kept.push(p);
            }
        }
        self.placed = kept;
        if evicted_ids.is_empty() {
            return;
        }
        let mut kept_imgs = Vec::with_capacity(self.live_images.len());
        for img in self.live_images.drain(..) {
            let was_evicted = evicted_ids.contains(&img.id);
            let still_placed = self.placed.iter().any(|p| p.image_id == img.id);
            if was_evicted && !still_placed {
                graphics::encode_delete_image(out, img.id);
                self.total_bytes = self.total_bytes.saturating_sub(img.bytes);
            } else {
                kept_imgs.push(img);
            }
        }
        self.live_images = kept_imgs;
    }

    fn emit_whole(
        &mut self,
        view: &FrameView<'_>,
        local_tx: &mut LocalTransfer,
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
            dst_cols: view.target_cells.map(|(c, _)| c),
            dst_rows: view.target_cells.map(|(_, r)| r),
            z,
        };

        // On SSH (inline transfer), pass through Chrome's already-compressed PNG
        // instead of re-compressing 6-10 MB of raw RGB with miniz_oxide.
        let mode = if !local_tx.is_local() {
            if let Some(png) = view.png_bytes {
                graphics::encode_png_upload_and_place(out, png, spec, place);
                "whole_png"
            } else {
                graphics::encode_rgb_upload_and_place(out, view.rgb, spec, place, local_tx);
                "whole_rgb"
            }
        } else {
            graphics::encode_rgb_upload_and_place(out, view.rgb, spec, place, local_tx);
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
            z,
            is_lossy: view.diff_tolerance > 0,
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

fn snap_rect_to_cells(
    rect: ChangedRect,
    w: u32,
    h: u32,
    cols: u16,
    rows: u16,
) -> (ChangedRect, u16, u16, u16, u16) {
    let w64 = w.max(1) as u64;
    let h64 = h.max(1) as u64;
    let c_tot = cols.max(1) as u64;
    let r_tot = rows.max(1) as u64;

    let c0 = ((rect.x as u64 * c_tot) / w64).min(c_tot - 1) as u16;
    let c1 = (((rect.x + rect.w) as u64 * c_tot).div_ceil(w64) as u16)
        .min(cols.max(1))
        .max(c0 + 1);
    let r0 = ((rect.y as u64 * r_tot) / h64).min(r_tot - 1) as u16;
    let r1 = (((rect.y + rect.h) as u64 * r_tot).div_ceil(h64) as u16)
        .min(rows.max(1))
        .max(r0 + 1);

    let x0 = ((c0 as u64 * w64) / c_tot).min(w.saturating_sub(1) as u64) as u32;
    let x1 = (((c1 as u64 * w64) / c_tot) as u32).min(w).max(x0 + 1);
    let y0 = ((r0 as u64 * h64) / r_tot).min(h.saturating_sub(1) as u64) as u32;
    let y1 = (((r1 as u64 * h64) / r_tot) as u32).min(h).max(y0 + 1);

    (
        ChangedRect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        },
        c0,
        r0,
        c1 - c0,
        r1 - r0,
    )
}

fn dominant_scroll_band(regions: &[ScrollRegion], total_w: u32) -> Option<(u32, u32, i32)> {
    let best = regions.iter().filter(|r| r.dy != 0).max_by_key(|r| r.w)?;
    if best.w * 3 >= total_w {
        Some((best.x, best.x + best.w, best.dy))
    } else {
        None
    }
}

fn shift_prev_rgb_band(prev_rgb: &mut [u8], w: u32, h: u32, sx0: u32, sx1: u32, dy: i32) {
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

fn copy_rects_into_prev(prev: &mut [u8], curr: &[u8], w: u32, rects: &[ChangedRect]) {
    let row_bytes = (w * 3) as usize;
    for r in rects {
        if r.x == 0 && r.w == w {
            let start = (r.y as usize) * row_bytes;
            let end = ((r.y + r.h) as usize) * row_bytes;
            prev[start..end].copy_from_slice(&curr[start..end]);
        } else {
            let x0_b = (r.x * 3) as usize;
            let len = (r.w * 3) as usize;
            for y in r.y..(r.y + r.h) {
                let off = (y as usize) * row_bytes + x0_b;
                prev[off..off + len].copy_from_slice(&curr[off..off + len]);
            }
        }
    }
}

fn slices_within_tol(a: &[u8], b: &[u8], tol: u8) -> bool {
    if tol == 0 || a == b {
        return a == b;
    }
    let (ac, ar) = a.as_chunks::<16>();
    let (bc, br) = b.as_chunks::<16>();
    for (x, y) in ac.iter().zip(bc.iter()) {
        if chunk16_differs(x, y, tol) {
            return false;
        }
    }
    ar.iter()
        .zip(br.iter())
        .all(|(&x, &y)| x.abs_diff(y) <= tol)
}

#[inline]
fn chunk16_differs(a: &[u8; 16], b: &[u8; 16], tol: u8) -> bool {
    let mut any = false;
    for i in 0..16 {
        any |= a[i].abs_diff(b[i]) > tol;
    }
    any
}

#[allow(clippy::too_many_arguments)]
fn verify_scroll_hint(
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

fn detect_scroll_regions_tol(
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

fn find_changed_rects(
    prev: &[u8],
    curr: &[u8],
    w: u32,
    h: u32,
    exposed: Option<ExposedBand>,
    tol: u8,
) -> (usize, Vec<ChangedRect>) {
    let row_bytes = (w * 3) as usize;
    let mut changed_px = 0usize;
    let mut rects = Vec::new();
    // (y0, min_x, max_x, is_exposed)
    let mut active: Option<(u32, u32, u32, bool)> = None;

    for y in 0..h {
        let off = (y as usize) * row_bytes;
        let exp_x = exposed.and_then(|e| {
            if y >= e.y0 && y < e.y1 {
                Some((e.x0, e.x1))
            } else {
                None
            }
        });
        let in_exposed = exp_x.is_some();
        let row_span = match exp_x {
            Some((0, x1)) if x1 == w => Some((0, w)),
            Some((ex0, ex1)) => {
                match diff_row_x_span(
                    &prev[off..off + row_bytes],
                    &curr[off..off + row_bytes],
                    tol,
                ) {
                    Some((dx0, dx1)) => Some((ex0.min(dx0), ex1.max(dx1))),
                    None => Some((ex0, ex1)),
                }
            }
            None => diff_row_x_span(
                &prev[off..off + row_bytes],
                &curr[off..off + row_bytes],
                tol,
            ),
        };
        if let Some((rx0, rx1)) = row_span {
            let row_w = rx1 - rx0;
            let should_flush = match active {
                Some((_, min_x, max_x, act_exp)) => {
                    let old_w = max_x - min_x;
                    let merged_w = max_x.max(rx1) - min_x.min(rx0);
                    in_exposed != act_exp || merged_w > old_w * 2 || old_w > row_w * 2
                }
                None => false,
            };
            if should_flush {
                if let Some((y0, min_x, max_x, _)) = active.take() {
                    let rw = max_x - min_x;
                    let rh = y - y0;
                    changed_px += (rw as usize) * (rh as usize);
                    rects.push(ChangedRect {
                        x: min_x,
                        y: y0,
                        w: rw,
                        h: rh,
                    });
                }
            }
            match active {
                Some((y0, min_x, max_x, act_exp)) => {
                    active = Some((y0, min_x.min(rx0), max_x.max(rx1), act_exp));
                }
                None => {
                    active = Some((y, rx0, rx1, in_exposed));
                }
            }
        } else if let Some((y0, min_x, max_x, _)) = active.take() {
            let rw = max_x - min_x;
            let rh = y - y0;
            changed_px += (rw as usize) * (rh as usize);
            rects.push(ChangedRect {
                x: min_x,
                y: y0,
                w: rw,
                h: rh,
            });
        }
    }
    if let Some((y0, min_x, max_x, _)) = active {
        let rw = max_x - min_x;
        let rh = h - y0;
        rects.push(ChangedRect {
            x: min_x,
            y: y0,
            w: rw,
            h: rh,
        });
    }
    let _ = changed_px;
    coalesce_changed_rects(rects, 8)
}

fn coalesce_changed_rects(rects: Vec<ChangedRect>, max_gap: u32) -> (usize, Vec<ChangedRect>) {
    let mut merged: Vec<ChangedRect> = Vec::with_capacity(rects.len());
    for r in rects {
        if let Some(last) = merged.last_mut() {
            let v_gap = r.y.saturating_sub(last.y + last.h);
            let nx0 = last.x.min(r.x);
            let nx1 = (last.x + last.w).max(r.x + r.w);
            let nw = nx1 - nx0;
            let max_w = last.w.max(r.w);
            if v_gap <= max_gap && nw * 2 <= max_w * 3 {
                last.x = nx0;
                last.w = nw;
                last.h = (r.y + r.h) - last.y;
                continue;
            }
        }
        merged.push(r);
    }
    let changed_px = merged.iter().map(|r| (r.w as usize) * (r.h as usize)).sum();
    (changed_px, merged)
}

fn first_diff_byte_tol(prev_row: &[u8], curr_row: &[u8], tol: u8) -> Option<usize> {
    let (ac, ar) = prev_row.as_chunks::<16>();
    let (bc, br) = curr_row.as_chunks::<16>();
    for (ci, (x, y)) in ac.iter().zip(bc.iter()).enumerate() {
        if chunk16_differs(x, y, tol) {
            let rel = x
                .iter()
                .zip(y.iter())
                .position(|(&a, &b)| a.abs_diff(b) > tol)?;
            return Some(ci * 16 + rel);
        }
    }
    let rel = ar
        .iter()
        .zip(br.iter())
        .position(|(&a, &b)| a.abs_diff(b) > tol)?;
    Some(ac.len() * 16 + rel)
}

fn last_diff_byte_tol(prev_row: &[u8], curr_row: &[u8], tol: u8, first: usize) -> usize {
    let (ac, ar) = prev_row.as_chunks::<16>();
    let (bc, br) = curr_row.as_chunks::<16>();
    if let Some(rel) = ar
        .iter()
        .zip(br.iter())
        .rposition(|(&a, &b)| a.abs_diff(b) > tol)
    {
        return ac.len() * 16 + rel;
    }
    for ci in (first / 16..ac.len()).rev() {
        if chunk16_differs(&ac[ci], &bc[ci], tol) {
            if let Some(rel) = ac[ci]
                .iter()
                .zip(bc[ci].iter())
                .rposition(|(&a, &b)| a.abs_diff(b) > tol)
            {
                return ci * 16 + rel;
            }
        }
    }
    first
}

fn diff_row_x_span(prev_row: &[u8], curr_row: &[u8], tol: u8) -> Option<(u32, u32)> {
    if prev_row == curr_row {
        return None;
    }
    if tol == 0 {
        let first = prev_row
            .iter()
            .zip(curr_row.iter())
            .position(|(a, b)| a != b)?;
        let last = prev_row
            .iter()
            .zip(curr_row.iter())
            .rposition(|(a, b)| a != b)?;
        return Some(((first / 3) as u32, (last / 3) as u32 + 1));
    }
    let first = first_diff_byte_tol(prev_row, curr_row, tol)?;
    let last = last_diff_byte_tol(prev_row, curr_row, tol, first);
    Some(((first / 3) as u32, (last / 3) as u32 + 1))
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
        let mut temp = LocalTransfer::Inline;

        let v1 = FrameView {
            rgb: &f1,
            png_bytes: None,
            w,
            h,
            cell_w: 8,
            cell_h: 16,
            row_offset: 0,
            force_whole: false,
            detect_scroll: true,
            diff_tolerance: 0,
            target_cells: None,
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
        let mut temp = LocalTransfer::Inline;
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
                detect_scroll: true,
                diff_tolerance: 0,
                target_cells: None,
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
                    detect_scroll: true,
                    diff_tolerance: 0,
                    target_cells: None,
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
        let mut temp = LocalTransfer::Inline;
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
                detect_scroll: true,
                diff_tolerance: 0,
                target_cells: None,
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
                    detect_scroll: true,
                    diff_tolerance: 0,
                    target_cells: None,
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
        let mut temp = LocalTransfer::Inline;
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
                detect_scroll: true,
                diff_tolerance: 0,
                target_cells: None,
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
                detect_scroll: true,
                diff_tolerance: 0,
                target_cells: None,
                scroll_dy_hint: Some(32),
            },
            &mut temp,
            &mut out,
        );
        assert_eq!(stats.mode, "scroll_delta");
        assert_eq!(stats.strips, 1);
        assert!(String::from_utf8_lossy(&out).contains("v=32,"));
    }

    #[test]
    fn video_subrect_crops_horizontally_and_evicts_covered_strips() {
        let w = 120;
        let h = 80;
        let base = make_pattern_frame(w, h, 0, 0);
        let mut layers = Layers::new();
        let mut temp = LocalTransfer::Inline;
        let mut out = Vec::new();
        layers.update(
            &FrameView {
                rgb: &base,
                png_bytes: None,
                w,
                h,
                cell_w: 8,
                cell_h: 16,
                row_offset: 1,
                force_whole: false,
                detect_scroll: false,
                diff_tolerance: 0,
                target_cells: None,
                scroll_dy_hint: None,
            },
            &mut temp,
            &mut out,
        );

        let mut cur = base.clone();
        for step in 1..=20u8 {
            for y in 16..36 {
                for x in 24..56 {
                    let idx = ((y * w + x) * 3) as usize;
                    cur[idx] = step.wrapping_mul(11);
                    cur[idx + 1] = step.wrapping_mul(23);
                    cur[idx + 2] = step.wrapping_mul(37);
                }
            }
            out.clear();
            let stats = layers.update(
                &FrameView {
                    rgb: &cur,
                    png_bytes: None,
                    w,
                    h,
                    cell_w: 8,
                    cell_h: 16,
                    row_offset: 1,
                    force_whole: false,
                    detect_scroll: false,
                    diff_tolerance: 0,
                    target_cells: None,
                    scroll_dy_hint: None,
                },
                &mut temp,
                &mut out,
            );
            assert_eq!(stats.mode, "delta");
            assert_eq!(stats.strips, 1);
            let s = String::from_utf8_lossy(&out);
            assert!(
                s.contains("s=32,v=20,"),
                "expected cropped 32x20 rect, got {s}"
            );
        }
        assert_eq!(layers.placed.len(), 2);
        assert_eq!(layers.live_images.len(), 2);

        out.clear();
        layers.reset(&mut out);
        assert!(String::from_utf8_lossy(&out).contains("a=d,d=A,q=2;"));
    }

    #[test]
    fn sidebar_and_sticky_header_still_use_scroll_delta() {
        let w = 200;
        let h = 160;
        let sidebar_w = 40;
        let header_h = 16;
        let make = |scroll_y: u32| {
            let mut rgb = make_pattern_frame(w, h, scroll_y, sidebar_w);
            for y in 0..header_h {
                for x in 0..w {
                    let idx = ((y * w + x) * 3) as usize;
                    rgb[idx] = 35;
                    rgb[idx + 1] = 40;
                    rgb[idx + 2] = 50;
                }
            }
            rgb
        };
        let f1 = make(0);
        let f2 = make(24);
        let mut layers = Layers::new();
        let mut tx = LocalTransfer::Inline;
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
                detect_scroll: true,
                diff_tolerance: 0,
                target_cells: None,
                scroll_dy_hint: None,
            },
            &mut tx,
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
                detect_scroll: true,
                diff_tolerance: 0,
                target_cells: None,
                scroll_dy_hint: Some(24),
            },
            &mut tx,
            &mut out,
        );
        assert_eq!(stats.mode, "scroll_delta");
        assert!(String::from_utf8_lossy(&out).contains("a=p,"));
    }

    #[test]
    fn jpeg_tolerance_ignores_minor_noise_but_emits_real_changes() {
        let w = 40;
        let h = 40;
        let f1 = make_pattern_frame(w, h, 0, 0);
        let mut f_noisy = f1.clone();
        for b in &mut f_noisy {
            *b = b.saturating_add(2);
        }
        let mut layers = Layers::new();
        let mut tx = LocalTransfer::Inline;
        let mut out = Vec::new();
        layers.update(
            &FrameView {
                rgb: &f1,
                png_bytes: None,
                w,
                h,
                cell_w: 8,
                cell_h: 16,
                row_offset: 0,
                force_whole: false,
                detect_scroll: false,
                diff_tolerance: 4,
                target_cells: None,
                scroll_dy_hint: None,
            },
            &mut tx,
            &mut out,
        );
        out.clear();
        let stats = layers.update(
            &FrameView {
                rgb: &f_noisy,
                png_bytes: None,
                w,
                h,
                cell_w: 8,
                cell_h: 16,
                row_offset: 0,
                force_whole: false,
                detect_scroll: false,
                diff_tolerance: 4,
                target_cells: None,
                scroll_dy_hint: None,
            },
            &mut tx,
            &mut out,
        );
        assert_eq!(stats.mode, "noop");

        let mut f_changed = f1.clone();
        f_changed[0] = f_changed[0].wrapping_add(80);
        out.clear();
        let stats2 = layers.update(
            &FrameView {
                rgb: &f_changed,
                png_bytes: None,
                w,
                h,
                cell_w: 8,
                cell_h: 16,
                row_offset: 0,
                force_whole: false,
                detect_scroll: false,
                diff_tolerance: 4,
                target_cells: None,
                scroll_dy_hint: None,
            },
            &mut tx,
            &mut out,
        );
        assert_eq!(stats2.mode, "delta");
    }

    #[test]
    fn scaled_target_cells_emits_c_r_for_whole_and_snapped_deltas() {
        let w = 100;
        let h = 60;
        let f1 = make_pattern_frame(w, h, 0, 0);
        let mut layers = Layers::new();
        let mut tx = LocalTransfer::Inline;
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
                detect_scroll: false,
                diff_tolerance: 4,
                target_cells: Some((50, 30)),
                scroll_dy_hint: None,
            },
            &mut tx,
            &mut out,
        );
        let s1 = String::from_utf8_lossy(&out);
        assert!(
            s1.contains(",c=50,r=30"),
            "expected whole c=50,r=30, got {s1}"
        );

        let mut f2 = f1.clone();
        for y in 10..20 {
            for x in 20..40 {
                let idx = ((y * w + x) * 3) as usize;
                f2[idx] = 250;
                f2[idx + 1] = 10;
                f2[idx + 2] = 10;
            }
        }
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
                detect_scroll: false,
                diff_tolerance: 4,
                target_cells: Some((50, 30)),
                scroll_dy_hint: None,
            },
            &mut tx,
            &mut out,
        );
        assert_eq!(stats.mode, "delta");
        let s2 = String::from_utf8_lossy(&out);
        assert!(
            s2.contains(",c=10,r=5"),
            "expected snapped c=10,r=5, got {s2}"
        );
    }

    #[test]
    fn jpeg_scroll_with_noise_uses_scroll_delta() {
        let w = 160;
        let h = 120;
        let f1 = make_pattern_frame(w, h, 0, 0);
        let mut f2 = make_pattern_frame(w, h, 24, 0);
        for (i, b) in f2.iter_mut().enumerate() {
            if i % 2 == 0 {
                *b = b.saturating_add(2);
            } else {
                *b = b.saturating_sub(2);
            }
        }
        let mut layers = Layers::new();
        let mut tx = LocalTransfer::Inline;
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
                detect_scroll: true,
                diff_tolerance: 4,
                target_cells: None,
                scroll_dy_hint: None,
            },
            &mut tx,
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
                detect_scroll: true,
                diff_tolerance: 4,
                target_cells: None,
                scroll_dy_hint: Some(24),
            },
            &mut tx,
            &mut out,
        );
        assert_eq!(stats.mode, "scroll_delta");
        assert!(String::from_utf8_lossy(&out).contains("a=p,"));
    }

    #[test]
    fn horizontal_split_preserves_z_order_below_sidebar_delta() {
        let w = 160;
        let h = 120;
        let sidebar_w = 40;
        let f1 = make_pattern_frame(w, h, 0, sidebar_w);
        // Frame 2: update a small badge inside the left sidebar.
        let mut f2 = f1.clone();
        for y in 10..30 {
            for x in 5..25 {
                let off = ((y * w + x) * 3) as usize;
                f2[off] = 250;
                f2[off + 1] = 10;
                f2[off + 2] = 10;
            }
        }
        // Frame 3: scroll the main body down while keeping the updated sidebar badge.
        let mut f3 = make_pattern_frame(w, h, 24, sidebar_w);
        for y in 10..30 {
            for x in 5..25 {
                let off = ((y * w + x) * 3) as usize;
                f3[off] = 250;
                f3[off + 1] = 10;
                f3[off + 2] = 10;
            }
        }

        let mut layers = Layers::new();
        let mut tx = LocalTransfer::Inline;
        let mut out = Vec::new();
        let base_view = |rgb| FrameView {
            rgb,
            png_bytes: None,
            w,
            h,
            cell_w: 8,
            cell_h: 16,
            row_offset: 1,
            force_whole: false,
            detect_scroll: true,
            diff_tolerance: 0,
            target_cells: None,
            scroll_dy_hint: None,
        };
        layers.update(&base_view(&f1), &mut tx, &mut out);
        layers.update(&base_view(&f2), &mut tx, &mut out);
        let sidebar_z = layers
            .placed
            .iter()
            .find(|p| p.x < sidebar_w && p.w < sidebar_w)
            .expect("sidebar delta placement")
            .z;

        let mut v3 = base_view(&f3);
        v3.scroll_dy_hint = Some(24);
        let stats = layers.update(&v3, &mut tx, &mut out);
        assert_eq!(stats.mode, "scroll_delta");

        // The split left piece of the base image must keep its lower z-index
        // so it never paints stale pixels over the newer sidebar delta.
        let base_left = layers
            .placed
            .iter()
            .find(|p| p.x == 0 && p.w == sidebar_w && p.h == h)
            .expect("split left base piece");
        assert!(base_left.z < sidebar_z);
    }
}
