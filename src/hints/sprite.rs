use std::collections::HashMap;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;

use super::HintSession;
use crate::term::size::TermSize;

pub const HINT_Z: i32 = -2;
const HINT_IMAGE_ID_BASE: u32 = 960_000;

const BORDER_RGBA: [u8; 4] = [45, 35, 10, 255];
const BG_RGBA: [u8; 4] = [245, 205, 50, 255];
const ACTIVE_FG_RGBA: [u8; 4] = [15, 15, 20, 255];
const MATCHED_FG_RGBA: [u8; 4] = [145, 120, 40, 255];

/// Infer base DPI scale for hint badges solely from terminal cell size
/// (matching `cli::resolve_default_scale`), independent of page zoom or font size.
pub fn badge_dpi_scale(cell_w: u16, cell_h: u16) -> f64 {
    if cell_h >= 26 || cell_w >= 14 {
        2.0
    } else {
        1.0
    }
}

/// Effective pixel scale combining terminal DPI scale with the user's `--hint-scale`.
pub fn effective_badge_scale(cell_w: u16, cell_h: u16, hint_scale: f64) -> f64 {
    (badge_dpi_scale(cell_w, cell_h) * hint_scale).clamp(0.5, 8.0)
}

fn scale_cache_key(px_scale: f64) -> u32 {
    (px_scale * 100.0).round() as u32
}

/// Pixel dimensions `(width, height)` for a badge with `label_chars` characters.
pub fn badge_dims(label_chars: usize, px_scale: f64) -> (u32, u32) {
    let n = label_chars.max(1) as u32;
    let s = px_scale.max(0.5);
    let w = ((6 * n + 5) as f64 * s).round().max(1.0) as u32;
    let h = (13.0 * s).round().max(1.0) as u32;
    (w, h)
}

/// 5x7 bitmap font (5 bits wide, MSB = bit 4 on left, 7 rows top to bottom).
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0E],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x0E, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x01, 0x0E],
        _ => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    }
}

fn badge_pixel_color(
    (bx, by): (u32, u32),
    (base_w, base_h): (u32, u32),
    chars: &[char],
    matched_len: usize,
) -> [u8; 4] {
    if bx == 0 || by == 0 || bx + 1 == base_w || by + 1 == base_h {
        return BORDER_RGBA;
    }
    if !(3..10).contains(&by) || bx < 3 {
        return BG_RGBA;
    }
    let rel_x = bx - 3;
    let char_idx = (rel_x / 6) as usize;
    let glyph_x = rel_x % 6;
    if char_idx >= chars.len() || glyph_x >= 5 {
        return BG_RGBA;
    }
    let row_bits = glyph_5x7(chars[char_idx])[(by - 3) as usize];
    if (row_bits >> (4 - glyph_x)) & 1 == 0 {
        return BG_RGBA;
    }
    if char_idx < matched_len {
        MATCHED_FG_RGBA
    } else {
        ACTIVE_FG_RGBA
    }
}

fn rasterize_badge_integer(chars: &[char], matched_len: usize, s: u32) -> (u32, u32, Vec<u8>) {
    let base_w = 6 * (chars.len().max(1) as u32) + 5;
    let base_h = 13u32;
    let w = base_w * s;
    let h = base_h * s;
    let mut rgba = vec![0u8; (w * h * 4) as usize];

    for by in 0..base_h {
        for bx in 0..base_w {
            let color = badge_pixel_color((bx, by), (base_w, base_h), chars, matched_len);
            for dy in 0..s {
                for dx in 0..s {
                    let idx = (((by * s + dy) * w + (bx * s + dx)) * 4) as usize;
                    rgba[idx..idx + 4].copy_from_slice(&color);
                }
            }
        }
    }

    (w, h, rgba)
}

fn sample_logical_box(
    x0: f64,
    x1: f64,
    y0: f64,
    y1: f64,
    base_dims: (u32, u32),
    chars: &[char],
    matched_len: usize,
) -> [u8; 4] {
    let (base_w, base_h) = base_dims;
    let bx_start = x0.floor().max(0.0) as u32;
    let bx_end = x1.ceil().min(base_w as f64).max(0.0) as u32;
    let by_start = y0.floor().max(0.0) as u32;
    let by_end = y1.ceil().min(base_h as f64).max(0.0) as u32;

    let mut r_acc = 0.0;
    let mut g_acc = 0.0;
    let mut b_acc = 0.0;
    let mut area_acc = 0.0;

    for by in by_start..by_end {
        let oy = (y1.min((by + 1) as f64) - y0.max(by as f64)).max(0.0);
        for bx in bx_start..bx_end {
            let ox = (x1.min((bx + 1) as f64) - x0.max(bx as f64)).max(0.0);
            let area = ox * oy;
            if area <= 0.0 {
                continue;
            }
            let c = badge_pixel_color((bx, by), base_dims, chars, matched_len);
            r_acc += c[0] as f64 * area;
            g_acc += c[1] as f64 * area;
            b_acc += c[2] as f64 * area;
            area_acc += area;
        }
    }

    if area_acc <= 0.0 {
        return BG_RGBA;
    }
    [
        (r_acc / area_acc).round().clamp(0.0, 255.0) as u8,
        (g_acc / area_acc).round().clamp(0.0, 255.0) as u8,
        (b_acc / area_acc).round().clamp(0.0, 255.0) as u8,
        255,
    ]
}

fn rasterize_badge_fractional(
    chars: &[char],
    matched_len: usize,
    px_scale: f64,
) -> (u32, u32, Vec<u8>) {
    let base_w = 6 * (chars.len().max(1) as u32) + 5;
    let base_h = 13u32;
    let (w, h) = badge_dims(chars.len(), px_scale);
    let border = px_scale.floor().max(1.0) as u32;
    let mut rgba = vec![0u8; (w * h * 4) as usize];

    if w <= 2 * border || h <= 2 * border {
        for chunk in rgba.as_chunks_mut::<4>().0 {
            chunk.copy_from_slice(&BORDER_RGBA);
        }
        return (w, h, rgba);
    }

    let inner_w = (w - 2 * border) as f64;
    let inner_h = (h - 2 * border) as f64;
    let log_w = (base_w - 2) as f64;
    let log_h = (base_h - 2) as f64;

    for py in 0..h {
        let on_y_border = py < border || py >= h - border;
        let y0 = 1.0 + ((py.saturating_sub(border)) as f64 / inner_h) * log_h;
        let y1 = 1.0 + ((py.saturating_sub(border) + 1) as f64 / inner_h) * log_h;
        for px in 0..w {
            let color = if on_y_border || px < border || px >= w - border {
                BORDER_RGBA
            } else {
                let x0 = 1.0 + ((px - border) as f64 / inner_w) * log_w;
                let x1 = 1.0 + ((px - border + 1) as f64 / inner_w) * log_w;
                sample_logical_box(x0, x1, y0, y1, (base_w, base_h), chars, matched_len)
            };
            let idx = ((py * w + px) * 4) as usize;
            rgba[idx..idx + 4].copy_from_slice(&color);
        }
    }

    (w, h, rgba)
}

pub fn rasterize_badge_rgba(label: &str, matched_len: usize, px_scale: f64) -> (u32, u32, Vec<u8>) {
    let chars: Vec<char> = label.chars().collect();
    let s = px_scale.max(0.5);
    if s >= 1.0 && (s - s.round()).abs() < 1e-6 {
        rasterize_badge_integer(&chars, matched_len, s.round() as u32)
    } else {
        rasterize_badge_fractional(&chars, matched_len, s)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct RenderedHint {
    label: String,
    matched_len: usize,
    px_x: u32,
    px_y: u32,
    scale_key: u32,
}

#[derive(Default)]
pub struct HintOverlay {
    uploaded: HashMap<(String, usize, u32), u32>,
    next_id: u32,
    last_rendered: Vec<RenderedHint>,
}

impl HintOverlay {
    pub fn new() -> Self {
        Self {
            uploaded: HashMap::new(),
            next_id: HINT_IMAGE_ID_BASE,
            last_rendered: Vec::new(),
        }
    }

    pub fn invalidate(&mut self) {
        self.uploaded.clear();
        self.next_id = HINT_IMAGE_ID_BASE;
        self.last_rendered.clear();
    }

    fn ensure_uploaded(
        &mut self,
        label_upper: &str,
        matched_len: usize,
        px_scale: f64,
        out: &mut Vec<u8>,
    ) -> u32 {
        let key = (
            label_upper.to_string(),
            matched_len,
            scale_cache_key(px_scale),
        );
        if let Some(&id) = self.uploaded.get(&key) {
            return id;
        }
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let (w, h, rgba) = rasterize_badge_rgba(label_upper, matched_len, px_scale);
        let b64 = BASE64.encode(&rgba);
        out.extend_from_slice(
            format!("\x1b_Ga=t,f=32,t=d,s={w},v={h},i={id},q=2;{b64}\x1b\\").as_bytes(),
        );
        self.uploaded.insert(key, id);
        id
    }

    pub fn sync(&mut self, session: Option<&HintSession>, term_size: TermSize, out: &mut Vec<u8>) {
        let (cell_w, cell_h) = term_size.cell_px();
        let cw = cell_w.max(1) as u32;
        let ch = cell_h.max(1) as u32;
        let px_scale = session
            .map(|s| effective_badge_scale(cell_w, cell_h, s.hint_scale()))
            .unwrap_or_else(|| badge_dpi_scale(cell_w, cell_h));
        let scale_key = scale_cache_key(px_scale);

        let desired: Vec<RenderedHint> = match session {
            Some(sess) => sess
                .matching()
                .into_iter()
                .filter(|t| t.visible && !t.label.is_empty())
                .map(|t| RenderedHint {
                    label: t.label.to_ascii_uppercase(),
                    matched_len: sess.typed.len().min(t.label.len()),
                    px_x: t.px_x,
                    px_y: t.px_y,
                    scale_key,
                })
                .collect(),
            None => Vec::new(),
        };

        if desired == self.last_rendered {
            return;
        }

        if !self.last_rendered.is_empty() {
            out.extend_from_slice(format!("\x1b_Ga=d,d=z,z={HINT_Z},q=2;\x1b\\").as_bytes());
        }

        for (idx, h) in desired.iter().enumerate() {
            let id = self.ensure_uploaded(&h.label, h.matched_len, px_scale, out);
            let col = (h.px_x / cw) as u16;
            let ox = h.px_x % cw;
            let row = (h.px_y / ch) as u16;
            let oy = h.px_y % ch;
            let pid = (idx + 1) as u32;
            out.extend_from_slice(format!("\x1b[{};{}H", row + 1, col + 1).as_bytes());
            out.extend_from_slice(
                format!("\x1b_Ga=p,i={id},p={pid},X={ox},Y={oy},q=2,C=1,z={HINT_Z};\x1b\\")
                    .as_bytes(),
            );
        }

        self.last_rendered = desired;
    }
}
