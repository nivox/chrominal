use std::time::{Duration, Instant};

use crate::base64;

pub const CURSOR_IMAGE_ID: u32 = 950_000;
pub const CURSOR_Z: i32 = -1;
const SPRITE_SIZE: u32 = 16;

pub struct VisualCursor {
    pub x: i32,
    pub y: i32,
    pub dragging: bool,
    uploaded: bool,
    last_hover_sent: Instant,
}

impl VisualCursor {
    pub fn new() -> Self {
        Self {
            x: 100,
            y: 100,
            dragging: false,
            uploaded: false,
            last_hover_sent: Instant::now() - Duration::from_secs(1),
        }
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

    pub fn encode_show(
        &mut self,
        cell_w: u16,
        cell_h: u16,
        row_offset: u16,
        scale: f64,
        out: &mut Vec<u8>,
    ) {
        if !self.uploaded {
            let rgba = pointer_sprite_rgba();
            let b64 = base64::encode(&rgba);
            out.extend_from_slice(
                format!(
                    "\x1b_Ga=t,f=32,t=d,s={SPRITE_SIZE},v={SPRITE_SIZE},i={CURSOR_IMAGE_ID},q=2;{b64}\x1b\\"
                )
                .as_bytes(),
            );
            self.uploaded = true;
        }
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
        self.dragging = false;
    }
}

/// 16x16 high-contrast white arrow with black outline on transparent background.
fn pointer_sprite_rgba() -> Vec<u8> {
    const PATTERN: [&str; 16] = [
        "B...............",
        "BB..............",
        "BWB.............",
        "BWWB............",
        "BWWWB...........",
        "BWWWWB..........",
        "BWWWWWB.........",
        "BWWWWWWB........",
        "BWWWWWWWB.......",
        "BWWWWWWWWB......",
        "BWWWWBBBBB......",
        "BWWBWWB.........",
        "BWB.BWWB........",
        "BB...BWWB.......",
        "B.....BWB.......",
        ".......BB.......",
    ];
    let mut out = Vec::with_capacity((SPRITE_SIZE * SPRITE_SIZE * 4) as usize);
    for row in PATTERN {
        for ch in row.chars() {
            match ch {
                'B' => out.extend_from_slice(&[0, 0, 0, 255]),
                'W' => out.extend_from_slice(&[255, 255, 255, 255]),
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
        let mut c = VisualCursor::new();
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
}
