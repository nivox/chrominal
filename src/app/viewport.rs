use std::time::{Duration, Instant};

use serde_json::json;

use super::decoder::{DecodedFrame, DecodedPayload};
use super::screencast::{ActiveFormat, ScreencastController};
use super::state::{AppState, EvalKind, StuckProbe};
use crate::engine::host::ChromeClient;
use crate::engine::window::WindowTracker;
use crate::input::mode::{Mode, Overlay};
use crate::term::graphics::{self, CellRect, LocalTransfer};
use crate::term::layers::{FrameView, Layers, UpdateStats};
use crate::term::size::TermSize;

pub(super) const ZOOM_LEVELS: &[u16] = &[50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200];

#[allow(dead_code)]
pub fn step_zoom(current: u16, delta: i32) -> u16 {
    step_zoom_in(current, delta, ZOOM_LEVELS)
}

pub fn step_zoom_in(current: u16, delta: i32, levels: &[u16]) -> u16 {
    if levels.is_empty() {
        return current;
    }
    let idx = levels
        .iter()
        .position(|&z| z >= current)
        .unwrap_or(levels.len() - 1);
    let next = (idx as i32 + delta).clamp(0, (levels.len() - 1) as i32) as usize;
    levels[next]
}

pub fn effective_scale(scale: f64, zoom_pct: u16) -> f64 {
    scale * (zoom_pct as f64 / 100.0)
}

pub fn zoomed_css_dims(width_px: u16, vp_height_px: u32, scale: f64, zoom_pct: u16) -> (u32, u32) {
    let factor = effective_scale(scale, zoom_pct);
    let w = ((width_px as f64) / factor).round().max(1.0) as u32;
    let h = ((vp_height_px as f64) / factor).round().max(1.0) as u32;
    (w, h)
}

pub(super) fn attach_target(
    state: &mut AppState,
    chrome: &mut ChromeClient,
    target_id: &str,
) -> Result<(), String> {
    if state.pending_attaches.values().any(|t| t == target_id) {
        return Ok(());
    }
    let id = chrome.send(
        "Target.attachToTarget",
        json!({ "targetId": target_id, "flatten": true }),
        None,
    )?;
    state.pending_attaches.insert(id, target_id.to_string());
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn switch_to_tab(
    state: &mut AppState,
    new_idx: usize,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    wt: &mut WindowTracker,
    layers: &mut Layers,
    extra_out: &mut Vec<u8>,
) {
    if new_idx >= state.tabs.len() || new_idx == state.tabs.active_idx {
        return;
    }
    if let Some((rgb, w, h)) = layers.prev_frame() {
        state.tabs.update_active_thumbnail(rgb, w, h);
    }
    if let Some(old_sid) = state.tabs.active_session_id() {
        let _ = chrome.send("Page.stopScreencast", json!({}), Some(old_sid));
    }
    state.reader_overlay_active = false;
    state.last_reader_article = None;
    state.scroll_pct = 0;
    state.tabs.activate(new_idx);
    activate_current_tab_screencast(state, chrome, term_size, scale, wt, layers, extra_out);
    if let Some(sid) = state.tabs.active_session_id() {
        let _ = chrome.send(
            "Runtime.evaluate",
            json!({ "expression": "if (window.__chrominalReportScroll) window.__chrominalReportScroll()" }),
            Some(sid),
        );
    }
}

pub(super) fn reset_viewport_graphics(
    state: &mut AppState,
    layers: &mut Layers,
    term_size: TermSize,
    scale: f64,
    out: &mut Vec<u8>,
) {
    state.frame_gen = state.frame_gen.wrapping_add(1);
    state.ready_frame = None;
    state.last_scroll_y = None;
    state.has_selection = false;
    state.click_tracker.reset();
    layers.reset(out);
    state.cursor.invalidate();
    state.hint_overlay.invalidate();
    if state.mode == Mode::Pointer {
        let (cw, ch) = term_size.cell_px();
        state.cursor.encode_show(
            cw,
            ch,
            state.row_offset(),
            effective_scale(scale, state.zoom_pct),
            out,
        );
    } else if state.mode == Mode::Caret {
        let (cw, ch) = term_size.cell_px();
        state.cursor.encode_show_caret(
            cw,
            ch,
            state.row_offset(),
            effective_scale(scale, state.zoom_pct),
            state.caret_height,
            out,
        );
    }
    if let Overlay::Picker(ref mut p) = state.overlay {
        p.invalidate_previews();
    }
}

pub(super) fn activate_current_tab_screencast(
    state: &mut AppState,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    wt: &mut WindowTracker,
    layers: &mut Layers,
    extra_out: &mut Vec<u8>,
) {
    reset_viewport_graphics(state, layers, term_size, scale, extra_out);
    chrome.flush_and_clear_acks();
    if let Some(tab) = state.tabs.active() {
        let _ = chrome.send(
            "Target.activateTarget",
            json!({ "targetId": tab.target_id }),
            None,
        );
        if let Some(sid) = tab.session_id.as_deref() {
            let _ = state.screencast.on_reset();
            let vp_rows = state.viewport_rows(term_size.rows);
            let _ = resize_viewport_zoomed(
                chrome,
                sid,
                term_size,
                vp_rows,
                scale,
                state.zoom_pct,
                &state.screencast,
                wt,
            );
        }
    }
    state.ui_dirty = true;
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_decoded_frame(
    df: DecodedFrame,
    term_size: TermSize,
    row_offset: u16,
    vp_rows: u16,
    force_whole: bool,
    detect_scroll: bool,
    scroll_dy_hint: Option<i32>,
    layers: &mut Layers,
    local_tx: &mut LocalTransfer,
    out: &mut Vec<u8>,
) -> (UpdateStats, f64) {
    let t_lay0 = Instant::now();
    let before_out = out.len();
    let fmt_str = if df.is_jpeg { "jpeg" } else { "png" };
    match df.payload {
        DecodedPayload::WholePng { png_bytes } => {
            out.extend_from_slice(&graphics::encode_whole_png_frame(
                &png_bytes,
                1,
                1,
                CellRect {
                    col: 0,
                    row: row_offset,
                    cols: term_size.cols,
                    rows: vp_rows,
                },
            ));
            let lay_ms = ms_f64(t_lay0.elapsed());
            if crate::trace::is_enabled() {
                crate::trace::log(
                    "frame_render",
                    json!({
                        "b64_len": df.b64_len,
                        "png_len": df.encoded_len,
                        "format": fmt_str,
                        "b64_ms": df.b64_ms,
                        "decode_ms": df.decode_ms,
                        "layers_ms": lay_ms,
                        "total_ms": ((df.b64_ms + df.decode_ms + lay_ms) * 100.0).round() / 100.0,
                        "mode": "whole_png",
                        "strips": 0,
                        "placed_count": 1,
                        "bytes_out": out.len().saturating_sub(before_out),
                    }),
                );
            }
            let (_, cell_h) = term_size.cell_px();
            let total_px = (term_size.width_px as u64) * (vp_rows as u64 * cell_h as u64);
            (UpdateStats::whole("whole_png", 1, total_px), lay_ms)
        }
        DecodedPayload::Rgb {
            png_bytes,
            w,
            h,
            rgb,
        } => {
            let (cell_w, cell_h) = term_size.cell_px();
            let vp_height_px = (vp_rows as u32) * (cell_h as u32);
            let target_cells = if w < (term_size.width_px as u32).saturating_sub(cell_w as u32)
                || h < vp_height_px.saturating_sub(cell_h as u32)
            {
                Some((term_size.cols, vp_rows))
            } else {
                None
            };
            let stats = layers.update(
                &FrameView {
                    rgb: &rgb,
                    png_bytes: png_bytes.as_deref(),
                    w,
                    h,
                    cell_w,
                    cell_h,
                    row_offset,
                    force_whole,
                    detect_scroll,
                    diff_tolerance: if df.is_jpeg { 8 } else { 0 },
                    target_cells,
                    scroll_dy_hint,
                },
                local_tx,
                out,
            );
            let lay_ms = ms_f64(t_lay0.elapsed());
            if crate::trace::is_enabled() {
                crate::trace::log(
                    "frame_render",
                    json!({
                        "b64_len": df.b64_len,
                        "png_len": df.encoded_len,
                        "format": fmt_str,
                        "b64_ms": df.b64_ms,
                        "decode_ms": df.decode_ms,
                        "layers_ms": lay_ms,
                        "total_ms": ((df.b64_ms + df.decode_ms + lay_ms) * 100.0).round() / 100.0,
                        "w": w,
                        "h": h,
                        "scroll_dy_hint": scroll_dy_hint,
                        "mode": stats.mode,
                        "strips": stats.strips,
                        "placed_count": stats.placed_count,
                        "bytes_out": out.len().saturating_sub(before_out),
                    }),
                );
            }
            (stats, lay_ms)
        }
    }
}

pub(super) fn ms_f64(d: Duration) -> f64 {
    (d.as_secs_f64() * 1000.0 * 100.0).round() / 100.0
}

pub(super) fn capture_dims(
    css_w: u32,
    css_h: u32,
    render_dpr: f64,
    max_w: u32,
    max_h: u32,
) -> (u32, u32) {
    let w = ((css_w as f64) * render_dpr).round().max(1.0) as u32;
    let h = ((css_h as f64) * render_dpr).round().max(1.0) as u32;
    (w.min(max_w.max(1)), h.min(max_h.max(1)))
}

pub(super) fn start_screencast(
    chrome: &mut ChromeClient,
    sid: &str,
    term_size: TermSize,
    vp_rows: u16,
    layout_scale: f64,
    zoom_pct: u16,
    sc: &ScreencastController,
) -> Result<(), String> {
    let (_, cell_h) = term_size.cell_px();
    let vp_height_px = (vp_rows as u32) * (cell_h as u32);
    let (css_w, css_h) = zoomed_css_dims(term_size.width_px, vp_height_px, layout_scale, zoom_pct);
    let render_dpr = sc.render_dpr(layout_scale, zoom_pct);
    let (mw, mh) = capture_dims(
        css_w,
        css_h,
        render_dpr,
        term_size.width_px as u32,
        vp_height_px,
    );
    let every_nth = sc.every_nth_frame();
    // Ack any pending frames before stopping so Chromium cleanly restarts the capturer.
    chrome.flush_and_clear_acks();
    let _ = chrome.send("Page.stopScreencast", json!({}), Some(sid));
    let params = match sc.active {
        ActiveFormat::Png => json!({
            "format": "png",
            "maxWidth": mw,
            "maxHeight": mh,
            "everyNthFrame": every_nth,
        }),
        ActiveFormat::Jpeg => json!({
            "format": "jpeg",
            "quality": sc.quality,
            "maxWidth": mw,
            "maxHeight": mh,
            "everyNthFrame": every_nth,
        }),
    };
    if crate::trace::is_enabled() {
        crate::trace::log(
            "screencast_format",
            json!({
                "format": match sc.active { ActiveFormat::Png => "png", ActiveFormat::Jpeg => "jpeg" },
                "max_w": mw,
                "max_h": mh,
                "quality": sc.quality,
                "render_dpr": (render_dpr * 100.0).round() / 100.0,
                "every_nth_frame": every_nth,
                "tier": sc.tier,
            }),
        );
    }
    chrome.send("Page.startScreencast", params, Some(sid))?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn resize_viewport_zoomed(
    chrome: &mut ChromeClient,
    sid: &str,
    term_size: TermSize,
    vp_rows: u16,
    layout_scale: f64,
    zoom_pct: u16,
    sc: &ScreencastController,
    wt: &mut WindowTracker,
) -> Result<(), String> {
    let (_, cell_h) = term_size.cell_px();
    let vp_height_px = (vp_rows as u32) * (cell_h as u32);
    let (css_w, css_h) = zoomed_css_dims(term_size.width_px, vp_height_px, layout_scale, zoom_pct);
    let render_dpr = sc.render_dpr(layout_scale, zoom_pct);
    let (win_w, win_h) = wt.desired_window_bounds((css_w, css_h));
    if let Some(wid) = wt.window_id {
        let _ = chrome.send(
            "Browser.setWindowBounds",
            json!({
                "windowId": wid,
                "bounds": {
                    "width": win_w,
                    "height": win_h,
                    "windowState": "normal",
                },
            }),
            None,
        );
    }
    chrome.send(
        "Emulation.setDeviceMetricsOverride",
        json!({
            "width": css_w,
            "height": css_h,
            "screenWidth": css_w,
            "screenHeight": css_h,
            "deviceScaleFactor": render_dpr,
            "mobile": false,
        }),
        Some(sid),
    )?;
    start_screencast(chrome, sid, term_size, vp_rows, layout_scale, zoom_pct, sc)?;
    Ok(())
}

pub(super) fn send_stuck_probe(state: &mut AppState, chrome: &mut ChromeClient) {
    if state.stuck_probe.is_some() {
        return;
    }
    if let Some(sid) = state.tabs.active_session_id().map(str::to_string) {
        if let Ok(eid) = chrome.send("Runtime.evaluate", json!({ "expression": "0" }), Some(&sid)) {
            state.pending_evals.insert(eid, EvalKind::StuckProbe);
            state.stuck_probe = Some(StuckProbe {
                eval_id: eid,
                sent_at: Instant::now(),
                session_id: sid,
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_zoom(
    state: &mut AppState,
    new_zoom: u16,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    wt: &mut WindowTracker,
    layers: &mut Layers,
    extra_out: &mut Vec<u8>,
) {
    if state.zoom_pct == new_zoom {
        return;
    }
    state.zoom_pct = new_zoom;
    let _ = state.screencast.on_reset();
    reset_viewport_graphics(state, layers, term_size, scale, extra_out);
    if let Some(sid) = state.tabs.active_session_id() {
        let _ = resize_viewport_zoomed(
            chrome,
            sid,
            term_size,
            state.viewport_rows(term_size.rows),
            scale,
            new_zoom,
            &state.screencast,
            wt,
        );
    }
    state.ui_dirty = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_steps_and_divides_viewport() {
        assert_eq!(step_zoom(100, 1), 110);
        assert_eq!(step_zoom(100, -1), 90);
        assert_eq!(step_zoom(200, 1), 200);
        assert_eq!(step_zoom(50, -1), 50);

        let (w, h) = zoomed_css_dims(800, 600, 1.0, 200);
        assert_eq!((w, h), (400, 300));
    }

    #[test]
    fn capture_dims_scales_by_render_dpr() {
        assert_eq!(capture_dims(1343, 1554, 2.0, 2686, 3108), (2686, 3108));
        assert_eq!(capture_dims(1343, 1554, 1.0, 2686, 3108), (1343, 1554));
        assert_eq!(capture_dims(1343, 1554, 1.5, 2686, 3108), (2015, 2331));
    }
}
