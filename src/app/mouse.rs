use std::time::{Duration, Instant};

use serde_json::json;

use super::viewport::effective_scale;
use crate::engine::chrome;
use crate::engine::host::ChromeClient;
use crate::term::input::{MouseEvent, MouseKind};
use crate::term::size::TermSize;

pub(super) const DOUBLE_CLICK_MAX_INTERVAL: Duration = Duration::from_millis(500);
pub(super) const DOUBLE_CLICK_MAX_DIST_CSS: i32 = 5;

#[derive(Default)]
pub(super) struct ClickTracker {
    pub(super) last_button: Option<u8>,
    pub(super) last_pos: (i32, i32),
    pub(super) last_down_at: Option<Instant>,
    pub(super) count: u8,
}

impl ClickTracker {
    pub(super) fn on_down(&mut self, button: u8, x: i32, y: i32, now: Instant) -> u8 {
        let within_time = self
            .last_down_at
            .is_some_and(|t| now.saturating_duration_since(t) <= DOUBLE_CLICK_MAX_INTERVAL);
        let within_dist = (x - self.last_pos.0).abs() <= DOUBLE_CLICK_MAX_DIST_CSS
            && (y - self.last_pos.1).abs() <= DOUBLE_CLICK_MAX_DIST_CSS;
        if self.last_button == Some(button) && within_time && within_dist {
            self.count = if self.count >= 3 { 1 } else { self.count + 1 };
        } else {
            self.count = 1;
        }
        self.last_button = Some(button);
        self.last_pos = (x, y);
        self.last_down_at = Some(now);
        self.count
    }

    pub(super) fn on_up(&self, button: u8) -> u8 {
        if self.last_button == Some(button) {
            self.count.max(1)
        } else {
            1
        }
    }

    pub(super) fn reset(&mut self) {
        self.last_button = None;
        self.last_down_at = None;
        self.count = 0;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn mouse_to_css(
    x: u16,
    y: u16,
    term_size: TermSize,
    row_offset: u16,
    vp_rows: u16,
    pixel_mouse: bool,
    scale: f64,
    zoom_pct: u16,
) -> Option<(i32, i32)> {
    let (cw, ch) = term_size.cell_px();
    let (px_x, px_y) = if pixel_mouse {
        (x.saturating_sub(1) as f64, y.saturating_sub(1) as f64)
    } else {
        (
            (x.saturating_sub(1) as f64 + 0.5) * (cw as f64),
            (y.saturating_sub(1) as f64 + 0.5) * (ch as f64),
        )
    };
    let top_px = (row_offset as f64) * (ch as f64);
    let bot_px = ((row_offset + vp_rows) as f64) * (ch as f64);
    if px_y < top_px || px_y >= bot_px {
        return None;
    }
    let factor = effective_scale(scale, zoom_pct);
    let css_x = (px_x / factor).round().max(0.0) as i32;
    let css_y = ((px_y - top_px) / factor).round().max(0.0) as i32;
    Some((css_x, css_y))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn dispatch_mouse(
    chrome: &mut ChromeClient,
    sid: &str,
    m: &MouseEvent,
    term_size: TermSize,
    row_offset: u16,
    vp_rows: u16,
    pixel_mouse: bool,
    scale: f64,
    zoom_pct: u16,
    click_tracker: &mut ClickTracker,
    last_mouse_css: &mut Option<(i32, i32)>,
) {
    let Some((x, y)) = mouse_to_css(
        m.x,
        m.y,
        term_size,
        row_offset,
        vp_rows,
        pixel_mouse,
        scale,
        zoom_pct,
    ) else {
        return;
    };
    *last_mouse_css = Some((x, y));
    let (kind, button, buttons, click_count) = match m.kind {
        MouseKind::Down(b) => (
            "mousePressed",
            mouse_button(b),
            mouse_button_mask(b),
            click_tracker.on_down(b, x, y, Instant::now()),
        ),
        MouseKind::Up(b) => ("mouseReleased", mouse_button(b), 0, click_tracker.on_up(b)),
        MouseKind::Move(btns) => {
            let btn = match btns {
                1 => "left",
                2 => "right",
                4 => "middle",
                _ => "none",
            };
            ("mouseMoved", btn, btns, 0)
        }
        _ => return,
    };
    let _ = chrome.send(
        "Input.dispatchMouseEvent",
        json!({
            "type": kind,
            "x": x,
            "y": y,
            "button": button,
            "buttons": buttons,
            "clickCount": click_count,
            "modifiers": chrome::cdp_modifiers(m.mods),
        }),
        Some(sid),
    );
}

pub(super) fn mouse_button(b: u8) -> &'static str {
    match b {
        1 => "middle",
        2 => "right",
        _ => "left",
    }
}

pub(super) fn mouse_button_mask(b: u8) -> u8 {
    match b {
        1 => 4,
        2 => 2,
        _ => 1,
    }
}

pub(super) fn mouse_to_cell(x: u16, y: u16, term_size: TermSize, pixel_mouse: bool) -> (u16, u16) {
    if pixel_mouse {
        let (cw, ch) = term_size.cell_px();
        (
            x.saturating_sub(1) / cw.max(1),
            y.saturating_sub(1) / ch.max(1),
        )
    } else {
        (x.saturating_sub(1), y.saturating_sub(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    pub(super) fn maps_mouse_coords_for_pixel_and_cell_modes() {
        let ts = TermSize {
            cols: 100,
            rows: 30,
            width_px: 1000,
            height_px: 600,
        };
        // Pixel mode: cell_h = 20, row_offset = 1 -> top bar is 0..20, bottom bar is 580..600.
        assert_eq!(mouse_to_css(201, 10, ts, 1, 28, true, 1.0, 100), None);
        assert_eq!(mouse_to_css(201, 590, ts, 1, 28, true, 1.0, 100), None);
        assert_eq!(
            mouse_to_css(201, 121, ts, 1, 28, true, 2.0, 100),
            Some((100, 50))
        );
        // Zoom 150% at scale 2.0 -> factor 3.0.
        assert_eq!(
            mouse_to_css(301, 111, ts, 1, 28, true, 2.0, 150),
            Some((100, 30))
        );
        // Cell mode: col 11 -> px_x = 10.5 * 10 = 105; row 3 -> px_y = 2.5 * 20 = 50 -> -20 = 30.
        assert_eq!(
            mouse_to_css(11, 3, ts, 1, 28, false, 1.0, 100),
            Some((105, 30))
        );
    }

    #[test]
    pub(super) fn click_tracker_counts_double_and_triple_clicks() {
        let mut ct = ClickTracker::default();
        let t0 = Instant::now();
        assert_eq!(ct.on_down(0, 100, 200, t0), 1);
        assert_eq!(ct.on_up(0), 1);

        // Rapid second click within 5px -> double click.
        let t1 = t0 + Duration::from_millis(200);
        assert_eq!(ct.on_down(0, 102, 198, t1), 2);
        assert_eq!(ct.on_up(0), 2);

        // Rapid third click -> triple click.
        let t2 = t1 + Duration::from_millis(200);
        assert_eq!(ct.on_down(0, 101, 200, t2), 3);
        assert_eq!(ct.on_up(0), 3);

        // Fourth click cycles back to 1.
        let t3 = t2 + Duration::from_millis(200);
        assert_eq!(ct.on_down(0, 101, 200, t3), 1);

        // Slow click (>500ms) resets to 1.
        let t4 = t3 + Duration::from_millis(600);
        assert_eq!(ct.on_down(0, 101, 200, t4), 1);

        // Moved >5px resets to 1.
        let t5 = t4 + Duration::from_millis(100);
        assert_eq!(ct.on_down(0, 120, 200, t5), 1);

        // Different button resets to 1.
        let t6 = t5 + Duration::from_millis(100);
        assert_eq!(ct.on_down(2, 120, 200, t6), 1);
        assert_eq!(ct.on_up(2), 1);
    }

    #[test]
    pub(super) fn effective_scale_and_zoomed_mouse_mapping() {
        assert!((effective_scale(1.0, 150) - 1.5).abs() < 1e-9);
        assert!((effective_scale(2.0, 50) - 1.0).abs() < 1e-9);
        let ts = TermSize {
            cols: 100,
            rows: 30,
            width_px: 1000,
            height_px: 600,
        };
        assert_eq!(
            mouse_to_css(151, 111, ts, 1, 28, true, 1.0, 150),
            Some((100, 60))
        );
        assert_eq!(
            mouse_to_css(101, 71, ts, 1, 28, true, 1.0, 50),
            Some((200, 100))
        );
    }
}
