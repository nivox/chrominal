use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;

use crate::input::mode::SelectionMode;

pub const CURSOR_IMAGE_ID: u32 = 950_000;
pub const CURSOR_Z: i32 = -1;
const SPRITE_SIZE: u32 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpriteKind {
    Pointer(u32),
    Caret(u32, u32),
}

pub struct PointerCursor {
    pub x: i32,
    pub y: i32,
    pub anchor: Option<(i32, i32)>,
    pub selection_mode: SelectionMode,
    uploaded: Option<SpriteKind>,
    last_hover_sent: Instant,
}

impl PointerCursor {
    pub fn new() -> Self {
        Self {
            x: 100,
            y: 100,
            anchor: None,
            selection_mode: SelectionMode::None,
            uploaded: None,
            last_hover_sent: Instant::now() - Duration::from_secs(1),
        }
    }

    pub fn is_selecting(&self) -> bool {
        self.anchor.is_some() && self.selection_mode.is_active()
    }

    pub fn clear_selection(&mut self) {
        self.anchor = None;
        self.selection_mode = SelectionMode::None;
    }

    pub fn invalidate(&mut self) {
        self.uploaded = None;
    }

    pub fn move_by(&mut self, dx: i32, dy: i32, max_x: i32, max_y: i32) {
        self.x = (self.x + dx).clamp(0, max_x.max(1));
        self.y = (self.y + dy).clamp(0, max_y.max(1));
    }

    pub fn should_send_hover(&mut self) -> bool {
        if self.last_hover_sent.elapsed() >= Duration::from_millis(50) {
            self.last_hover_sent = Instant::now();
            true
        } else {
            false
        }
    }

    fn ensure_sprite_uploaded(&mut self, kind: SpriteKind, w: u32, h: u32, out: &mut Vec<u8>) {
        if self.uploaded == Some(kind) {
            return;
        }
        let rgba = match kind {
            SpriteKind::Pointer(size) => pointer_sprite_rgba(size),
            SpriteKind::Caret(cw, ch) => caret_sprite_rgba(cw, ch),
        };
        let b64 = BASE64.encode(&rgba);
        out.extend_from_slice(
            format!("\x1b_Ga=t,f=32,t=d,s={w},v={h},i={CURSOR_IMAGE_ID},q=2;{b64}\x1b\\")
                .as_bytes(),
        );
        self.uploaded = Some(kind);
    }

    pub fn encode_show(
        &mut self,
        cell_w: u16,
        cell_h: u16,
        row_offset: u16,
        scale: f64,
        out: &mut Vec<u8>,
    ) {
        let size = scaled_sprite_size(scale);
        self.ensure_sprite_uploaded(SpriteKind::Pointer(size), size, size, out);
        self.encode_place(cell_w, cell_h, row_offset, scale, out);
    }

    pub fn encode_show_caret(
        &mut self,
        cell_w: u16,
        cell_h: u16,
        row_offset: u16,
        scale: f64,
        height_css: i32,
        out: &mut Vec<u8>,
    ) {
        let h_css = height_css.max(10) as f64;
        let h = (h_css * scale).round().clamp(10.0, 96.0) as u32;
        let w = (h_css * 0.55 * scale).round().clamp(8.0, 36.0) as u32;
        self.ensure_sprite_uploaded(SpriteKind::Caret(w, h), w, h, out);
        self.encode_place(cell_w, cell_h, row_offset, scale, out);
    }

    pub fn encode_place(
        &self,
        cell_w: u16,
        cell_h: u16,
        row_offset: u16,
        scale: f64,
        out: &mut Vec<u8>,
    ) {
        let cw = cell_w.max(1) as u32;
        let ch = cell_h.max(1) as u32;
        let px = ((self.x as f64) * scale).round().max(0.0) as u32;
        let py = ((self.y as f64) * scale).round().max(0.0) as u32;
        let col = (px / cw) as u16;
        let ox = px % cw;
        let row = row_offset + (py / ch) as u16;
        let oy = py % ch;
        out.extend_from_slice(format!("\x1b[{};{}H", row + 1, col + 1).as_bytes());
        out.extend_from_slice(
            format!("\x1b_Ga=p,i={CURSOR_IMAGE_ID},p=1,X={ox},Y={oy},q=2,C=1,z={CURSOR_Z};\x1b\\")
                .as_bytes(),
        );
    }

    pub fn encode_hide(&mut self, out: &mut Vec<u8>) {
        out.extend_from_slice(
            format!("\x1b_Ga=d,d=i,i={CURSOR_IMAGE_ID},p=1,q=2;\x1b\\").as_bytes(),
        );
        self.clear_selection();
    }
}

fn scaled_sprite_size(scale: f64) -> u32 {
    ((SPRITE_SIZE as f64) * scale).round().clamp(8.0, 128.0) as u32
}

/// Terminal-style translucent block cursor (dark outer outline, bright cyan inner frame,
/// semi-transparent cyan fill) so the character underneath stays legible on light and dark pages.
fn caret_sprite_rgba(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let outer_y = y == 0 || y + 1 == h;
        let inner_y = y == 1 || y + 2 == h;
        for x in 0..w {
            let outer_x = x == 0 || x + 1 == w;
            let inner_x = x == 1 || x + 2 == w;
            if outer_x || outer_y {
                out.extend_from_slice(&[15, 20, 28, 235]);
            } else if inner_x || inner_y {
                out.extend_from_slice(&[75, 230, 255, 255]);
            } else {
                out.extend_from_slice(&[75, 230, 255, 115]);
            }
        }
    }
    out
}

/// High-contrast white arrow with black outline on transparent background,
/// nearest-neighbor scaled from the 16x16 base pattern to `size x size`.
fn pointer_sprite_rgba(size: u32) -> Vec<u8> {
    const PATTERN: [&[u8]; 16] = [
        b"B...............",
        b"BB..............",
        b"BWB.............",
        b"BWWB............",
        b"BWWWB...........",
        b"BWWWWB..........",
        b"BWWWWWB.........",
        b"BWWWWWWB........",
        b"BWWWWWWWB.......",
        b"BWWWWWWWWB......",
        b"BWWWWBBBBB......",
        b"BWWBWWB.........",
        b"BWB.BWWB........",
        b"BB...BWWB.......",
        b"B.....BWB.......",
        b".......BB.......",
    ];
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        let sy = ((y * SPRITE_SIZE) / size).min(SPRITE_SIZE - 1) as usize;
        let row = PATTERN[sy];
        for x in 0..size {
            let sx = ((x * SPRITE_SIZE) / size).min(SPRITE_SIZE - 1) as usize;
            match row[sx] {
                b'B' => out.extend_from_slice(&[0, 0, 0, 255]),
                b'W' => out.extend_from_slice(&[255, 255, 255, 255]),
                _ => out.extend_from_slice(&[0, 0, 0, 0]),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_upload_place_and_hide_sequences() {
        let mut c = PointerCursor::new();
        let mut out = Vec::new();
        c.encode_show(8, 16, 1, 1.0, &mut out);
        let s = String::from_utf8_lossy(&out);
        assert!(s.contains("a=t,f=32,t=d,s=16,v=16,i=950000"));
        assert!(s.contains("a=p,i=950000,p=1,"));
        assert!(s.contains("z=-1"));

        out.clear();
        c.encode_show(8, 16, 1, 1.0, &mut out);
        let s2 = String::from_utf8_lossy(&out);
        assert!(!s2.contains("a=t,"), "sprite should only be uploaded once");
        assert!(s2.contains("a=p,i=950000"));

        out.clear();
        c.encode_hide(&mut out);
        assert!(String::from_utf8_lossy(&out).contains("a=d,d=i,i=950000"));
    }

    #[test]
    fn scales_sprite_and_reuploads_on_scale_change_or_invalidate() {
        let mut c = PointerCursor::new();
        let mut out = Vec::new();
        c.encode_show(8, 16, 1, 2.0, &mut out);
        let s = String::from_utf8_lossy(&out);
        assert!(s.contains("a=t,f=32,t=d,s=32,v=32,i=950000"));

        out.clear();
        c.encode_show(8, 16, 1, 2.0, &mut out);
        assert!(!String::from_utf8_lossy(&out).contains("a=t,"));

        c.invalidate();
        out.clear();
        c.encode_show(8, 16, 1, 2.0, &mut out);
        assert!(String::from_utf8_lossy(&out).contains("a=t,f=32,t=d,s=32,v=32,i=950000"));

        out.clear();
        c.encode_show(8, 16, 1, 1.5, &mut out);
        assert!(String::from_utf8_lossy(&out).contains("a=t,f=32,t=d,s=24,v=24,i=950000"));
    }

    #[test]
    fn uploads_caches_and_switches_caret_sprite() {
        let mut c = PointerCursor::new();
        let mut out = Vec::new();
        c.encode_show_caret(8, 16, 1, 1.0, 18, &mut out);
        let s = String::from_utf8_lossy(&out);
        assert!(s.contains("a=t,f=32,t=d,s=10,v=18,i=950000"));
        assert!(s.contains("a=p,i=950000,p=1,"));

        out.clear();
        c.encode_show_caret(8, 16, 1, 1.0, 18, &mut out);
        assert!(!String::from_utf8_lossy(&out).contains("a=t,"));

        out.clear();
        c.encode_show(8, 16, 1, 1.0, &mut out);
        assert!(String::from_utf8_lossy(&out).contains("a=t,f=32,t=d,s=16,v=16,i=950000"));
    }
}
