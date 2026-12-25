mod cdp;
mod commands;
mod decoder;
mod input;
mod modes;
mod mouse;
mod overlays;
mod perf;
mod picker;
mod screencast;
mod state;
mod ui;
mod viewport;

use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::thread;
use std::time::{Duration, Instant};

use ratatui::layout::Rect;
use ratatui::Terminal;
use serde_json::json;

use cdp::handle_cdp_message;
use decoder::{DecodeRequest, FrameDecoderThread};
use input::{handle_key, handle_paste, spawn_cdp_reader, spawn_input_reader};
use mouse::{dispatch_mouse, mouse_to_css};
use overlays::handle_context_menu_mouse;
use screencast::{ScreencastAction, SUBSTANTIAL_PX};
use state::{AppEvent, AppState, PendingEditor};
use ui::{draw_ui, navigate_url, write_active_input_js};
#[cfg(test)]
pub(crate) use ui::{
    write_active_input_js as test_write_active_input_js,
    CHECK_ACTIVE_EDITABLE_JS as TEST_CHECK_ACTIVE_EDITABLE_JS,
    READ_ACTIVE_INPUT_JS as TEST_READ_ACTIVE_INPUT_JS,
};
use viewport::{
    render_decoded_frame, reset_viewport_graphics, resize_viewport_zoomed, start_screencast,
    zoomed_css_dims,
};

use crate::app::viewport::activate_current_tab_screencast;
use crate::cli::{self, CliArgs};
use crate::engine::chrome;
use crate::engine::host::{ChromeClient, ChromeHostConfig};
use crate::engine::window::WindowTracker;
use crate::input::keymap;
use crate::input::mode::{Mode, Overlay};
use crate::profile;
use crate::term::graphics;
use crate::term::input::{Modifiers, MouseEvent, MouseKind, TermEvent};
use crate::term::layers::Layers;
use crate::term::size::TermSize;
use crate::term::tty::{self, RawTty, WriterThread};
use crate::ui::backend::AnsiBackend;
use crate::ui::reader;

pub fn run(args: CliArgs) -> Result<(), String> {
    tty::install_signal_handlers();
    let chrome_bin = chrome::discover_chrome(args.config.browser.chrome.as_deref())?;
    let profile_dir = match args.config.browser.profile_dir.as_deref() {
        Some(raw) => {
            let home = std::env::var("HOME").ok();
            crate::config::expand_tilde(raw, home.as_deref())
        }
        None => profile::default_profile_dir()?,
    };
    profile::ensure_secure_dir(&profile_dir)?;
    let start_page_url = profile::ensure_start_page(&profile_dir)?;

    let mut raw_tty = RawTty::enter()?;
    let (caps, mut local_tx) = graphics::probe_terminal_caps()?;
    let mut term_size = TermSize::query()?;
    let mut cached_cell_px = term_size.cell_px();
    let mut layout_scale = args
        .config
        .display
        .scale
        .as_option()
        .unwrap_or_else(|| cli::resolve_default_scale(cached_cell_px.0, cached_cell_px.1));
    if crate::trace::is_enabled() {
        crate::trace::log(
            "term_size",
            json!({
                "cols": term_size.cols,
                "rows": term_size.rows,
                "width_px": term_size.width_px,
                "height_px": term_size.height_px,
                "cell_w": cached_cell_px.0,
                "cell_h": cached_cell_px.1,
                "layout_scale": layout_scale,
            }),
        );
    }
    raw_tty
        .enter_alt_screen(caps.pixel_mouse)
        .map_err(|e| format!("failed to enter alt screen: {e}"))?;

    let (mut chrome, cdp_reader) = ChromeClient::connect_or_spawn(&ChromeHostConfig {
        chrome_bin: &chrome_bin,
        profile_dir: &profile_dir,
        scale: layout_scale,
        no_autoplay: !args.config.browser.autoplay,
        chrome_args: &args.config.browser.chrome_args,
        clear_history_on_exit: args.config.browser.clear_history_on_exit,
    })?;

    let (tx, rx) = mpsc::channel::<AppEvent>();
    let input_paused = Arc::new(AtomicBool::new(false));
    let input_is_paused = Arc::new(AtomicBool::new(false));
    spawn_cdp_reader(cdp_reader, tx.clone());
    spawn_input_reader(
        tx.clone(),
        Arc::clone(&input_paused),
        Arc::clone(&input_is_paused),
    );
    let decoder = FrameDecoderThread::spawn(tx.clone());

    let writer_tx = tx;
    let writer = WriterThread::spawn(Some(Box::new(move || {
        let _ = writer_tx.send(AppEvent::WriterIdle);
    })));

    let backend = AnsiBackend::new(
        term_size.cols,
        term_size.rows,
        term_size.width_px,
        term_size.height_px,
    );
    let mut terminal = Terminal::new(backend).map_err(|e| format!("ratatui init: {e}"))?;

    let force_whole = args.config.display.whole_frame || caps.force_whole_frame;
    let mut layers = Layers::new();
    let mut window_tracker = WindowTracker::new(cfg!(target_os = "macos"));
    let mut state = AppState::new(&args, profile_dir.clone(), start_page_url);
    state.term_colors = caps.colors;
    state.force_whole = force_whole;

    let version_id = chrome.send("Browser.getVersion", json!({}), None)?;
    chrome.send(
        "Target.setDiscoverTargets",
        json!({ "discover": true }),
        None,
    )?;
    let get_targets_id = chrome.send("Target.getTargets", json!({}), None)?;

    let mut last_activity = Instant::now();
    let mut last_scroll_input = Instant::now() - Duration::from_secs(1);
    let mut last_substantial_change = Instant::now();
    let mut last_mouse_hover = Instant::now() - Duration::from_secs(1);
    let mut last_ack = Instant::now() - Duration::from_secs(1);
    let mut last_resize_poll = Instant::now();
    let mut last_spinner = Instant::now();
    let mut focused = true;
    let mut reader_graphics_hidden = false;

    loop {
        if tty::exit_requested() || state.quit {
            break;
        }

        let mut batch = Vec::new();
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(ev) => {
                batch.push(ev);
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        let batch_start_gen = state.frame_gen;
        let mut newest_frame: Option<(u64, String, String, Option<i32>)> = None;
        let mut extra_out = Vec::new();
        let mut last_mouse_move: Option<MouseEvent> = None;
        let mut wheel_delta: i32 = 0;
        let mut last_wheel_pos: Option<(u16, u16, Modifiers)> = None;

        for ev in batch {
            match ev {
                AppEvent::Term(tev) => match tev {
                    TermEvent::Focus(f) => focused = f,
                    TermEvent::ClipboardRead(text) => {
                        last_activity = Instant::now();
                        if let Some((new_tab, _)) = state.pending_clip_open.take() {
                            let url = keymap::normalize_url_with(
                                &text,
                                &state.config.browser.search_engine,
                            );
                            navigate_url(
                                &mut chrome,
                                state.tabs.active_session_id(),
                                &url,
                                new_tab,
                            );
                            if !new_tab {
                                if let Some(t) = state.tabs.active_mut() {
                                    t.url = url;
                                    t.loading = true;
                                }
                            }
                            state.ui_dirty = true;
                        }
                    }
                    TermEvent::Paste(text) => {
                        last_activity = Instant::now();
                        handle_paste(&mut state, &mut chrome, &text);
                    }
                    TermEvent::Mouse(m) => {
                        if matches!(state.overlay, Overlay::ContextMenu(_)) {
                            last_activity = Instant::now();
                            handle_context_menu_mouse(
                                &mut state,
                                &m,
                                &mut chrome,
                                term_size,
                                caps.pixel_mouse,
                                &mut extra_out,
                            );
                        } else if matches!(state.overlay, Overlay::None)
                            && !matches!(
                                state.mode,
                                Mode::Pointer | Mode::Caret | Mode::Hints | Mode::Jump
                            )
                        {
                            match m.kind {
                                MouseKind::Move(buttons) => {
                                    if buttons != 0 {
                                        last_activity = Instant::now();
                                    }
                                    last_mouse_move = Some(m);
                                }
                                MouseKind::WheelUp => {
                                    last_activity = Instant::now();
                                    last_scroll_input = Instant::now();
                                    wheel_delta -= 120;
                                    last_wheel_pos = Some((m.x, m.y, m.mods));
                                }
                                MouseKind::WheelDown => {
                                    last_activity = Instant::now();
                                    last_scroll_input = Instant::now();
                                    wheel_delta += 120;
                                    last_wheel_pos = Some((m.x, m.y, m.mods));
                                }
                                _ => {
                                    last_activity = Instant::now();
                                    if let Some(sid) = state.tabs.active_session_id() {
                                        if let Some(mv) = last_mouse_move.take() {
                                            dispatch_mouse(
                                                &mut chrome,
                                                sid,
                                                &mv,
                                                term_size,
                                                state.row_offset(),
                                                state.viewport_rows(term_size.rows),
                                                caps.pixel_mouse,
                                                layout_scale,
                                                state.zoom_pct,
                                                &mut state.click_tracker,
                                                &mut state.last_mouse_css,
                                            );
                                        }
                                        dispatch_mouse(
                                            &mut chrome,
                                            sid,
                                            &m,
                                            term_size,
                                            state.row_offset(),
                                            state.viewport_rows(term_size.rows),
                                            caps.pixel_mouse,
                                            layout_scale,
                                            state.zoom_pct,
                                            &mut state.click_tracker,
                                            &mut state.last_mouse_css,
                                        );
                                    }
                                }
                            }
                        }
                    }
                    TermEvent::Key(key) => {
                        last_activity = Instant::now();
                        last_scroll_input = Instant::now();
                        if crate::trace::is_enabled() {
                            crate::trace::log(
                                "input_key",
                                json!({
                                    "code": format!("{:?}", key.code),
                                    "ctrl": key.mods.ctrl,
                                    "shift": key.mods.shift,
                                }),
                            );
                        }
                        handle_key(
                            &mut state,
                            &key,
                            &mut chrome,
                            term_size,
                            layout_scale,
                            &mut window_tracker,
                            &mut layers,
                            &mut extra_out,
                        );
                    }
                },
                AppEvent::CdpClosed => {
                    if !chrome.received_any() {
                        decoder.shutdown();
                        writer.shutdown();
                        return Err("Chrome host closed before responding".to_string());
                    }
                    state.quit = true;
                }
                AppEvent::WriterIdle => {}
                AppEvent::FrameDecoded(df) => {
                    if df.gen == state.frame_gen
                        && Some(df.session_id.as_str()) == state.tabs.active_session_id()
                    {
                        state.ready_frame = Some(df);
                    }
                }
                AppEvent::Cdp(mut msg) => {
                    chrome.mark_received();
                    handle_cdp_message(
                        &mut state,
                        &mut msg,
                        version_id,
                        get_targets_id,
                        &mut chrome,
                        term_size,
                        layout_scale,
                        &mut window_tracker,
                        &mut layers,
                        &mut newest_frame,
                        &mut extra_out,
                    )?;
                }
            }
        }

        if state.frame_gen != batch_start_gen {
            decoder.clear_pending();
        }

        if state.quit {
            break;
        }

        if let Some(sid) = state.tabs.active_session_id() {
            let row_offset = state.row_offset();
            let vp_rows = state.viewport_rows(term_size.rows);
            if let Some(m) = last_mouse_move {
                let is_hover = matches!(m.kind, MouseKind::Move(0));
                if !is_hover || last_mouse_hover.elapsed() >= Duration::from_millis(33) {
                    if is_hover {
                        last_mouse_hover = Instant::now();
                    }
                    dispatch_mouse(
                        &mut chrome,
                        sid,
                        &m,
                        term_size,
                        row_offset,
                        vp_rows,
                        caps.pixel_mouse,
                        layout_scale,
                        state.zoom_pct,
                        &mut state.click_tracker,
                        &mut state.last_mouse_css,
                    );
                }
            }
            if state.pending_scroll != (0, 0) {
                let (raw_dx, raw_dy) = std::mem::take(&mut state.pending_scroll);
                let (_, cell_h) = term_size.cell_px();
                let vp_height_px = (vp_rows as u32) * (cell_h as u32);
                let (css_w, css_h) = zoomed_css_dims(
                    term_size.width_px,
                    vp_height_px,
                    layout_scale,
                    state.zoom_pct,
                );
                let max_dx = (css_w as i32 / 3).max(160);
                let max_dy = (css_h as i32 / 3).max(160);
                let dx = raw_dx.clamp(-max_dx, max_dx);
                let dy = raw_dy.clamp(-max_dy, max_dy);
                let _ = chrome.send(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseWheel",
                        "x": (css_w / 2) as i32,
                        "y": (css_h / 2) as i32,
                        "deltaX": dx,
                        "deltaY": dy,
                    }),
                    Some(sid),
                );
            }
            if wheel_delta != 0 {
                if let Some((wx, wy, wmods)) = last_wheel_pos {
                    if let Some((cx, cy)) = mouse_to_css(
                        wx,
                        wy,
                        term_size,
                        row_offset,
                        vp_rows,
                        caps.pixel_mouse,
                        layout_scale,
                        state.zoom_pct,
                    ) {
                        let _ = chrome.send(
                            "Input.dispatchMouseEvent",
                            json!({
                                "type": "mouseWheel",
                                "x": cx,
                                "y": cy,
                                "deltaX": 0,
                                "deltaY": wheel_delta,
                                "modifiers": chrome::cdp_modifiers(wmods),
                            }),
                            Some(sid),
                        );
                    }
                }
            }
        }

        if let Some((new_tab, deadline)) = state.pending_clip_open {
            if Instant::now() >= deadline {
                state.pending_clip_open = None;
                if let Some(yanked) = state.last_yank.clone() {
                    let url =
                        keymap::normalize_url_with(&yanked, &state.config.browser.search_engine);
                    navigate_url(&mut chrome, state.tabs.active_session_id(), &url, new_tab);
                    if !new_tab {
                        if let Some(t) = state.tabs.active_mut() {
                            t.url = url;
                        }
                    }
                    state.ui_dirty = true;
                } else {
                    state.set_notice("Clipboard unavailable");
                }
            }
        }

        if let Some(ref probe) = state.stuck_probe {
            if probe.is_timed_out(Instant::now()) {
                let sid = probe.session_id.clone();
                state.stuck_probe = None;
                let _ = chrome.send("Runtime.terminateExecution", json!({}), Some(&sid));
                state.set_notice("Terminated unresponsive script");
            }
        }

        if let Some((_, until)) = &state.status_notice {
            if Instant::now() >= *until {
                state.status_notice = None;
                state.ui_dirty = true;
            }
        }

        if state.active_loading() && last_spinner.elapsed() >= Duration::from_millis(120) {
            last_spinner = Instant::now();
            state.spinner_tick = state.spinner_tick.wrapping_add(1);
            state.ui_dirty = true;
        }

        let mut frame_buf = extra_out;
        let reader_visible =
            matches!(state.overlay, Overlay::Reader(_)) || state.suspended_reader.is_some();
        if reader_visible && !reader_graphics_hidden {
            reader_graphics_hidden = true;
            layers.reset(&mut frame_buf);
            state.ready_frame = None;
            newest_frame = None;
            state.ui_dirty = true;
        } else if !reader_visible && reader_graphics_hidden {
            reader_graphics_hidden = false;
            activate_current_tab_screencast(
                &mut state,
                &mut chrome,
                term_size,
                layout_scale,
                &mut window_tracker,
                &mut layers,
                &mut frame_buf,
            );
            state.ui_dirty = true;
        }

        let effective_force_whole = force_whole;
        if reader_visible {
            state.ready_frame = None;
        } else if let Some((gen, sid, data_b64, scroll_y)) = newest_frame.take() {
            if gen == state.frame_gen && Some(sid.as_str()) == state.tabs.active_session_id() {
                decoder.submit(DecodeRequest {
                    gen,
                    session_id: sid,
                    data_b64,
                    scroll_y,
                    force_whole: effective_force_whole,
                    max_width_px: term_size.width_px as u32,
                });
            }
        }

        let row_offset = state.row_offset();
        let vp_rows = state.viewport_rows(term_size.rows);

        if writer.is_idle() && !reader_visible {
            if let Some(df) = state.ready_frame.take() {
                if df.gen == state.frame_gen
                    && Some(df.session_id.as_str()) == state.tabs.active_session_id()
                {
                    let render_dpr = state.screencast.render_dpr(layout_scale, state.zoom_pct);
                    let scroll_dy_hint = match (state.last_scroll_y, df.scroll_y) {
                        (Some(prev), Some(curr)) if curr != prev => {
                            Some(((curr - prev) as f64 * render_dpr).round() as i32)
                        }
                        _ => None,
                    };
                    if df.scroll_y.is_some() {
                        state.last_scroll_y = df.scroll_y;
                    }
                    let detect_scroll = scroll_dy_hint.is_some()
                        || last_scroll_input.elapsed() <= Duration::from_millis(300);
                    let encoded_len = df.encoded_len;
                    let decode_total_ms = df.b64_ms + df.decode_ms;
                    let (stats, layers_ms) = render_decoded_frame(
                        df,
                        term_size,
                        row_offset,
                        vp_rows,
                        effective_force_whole,
                        detect_scroll,
                        scroll_dy_hint,
                        &mut layers,
                        &mut local_tx,
                        &mut frame_buf,
                    );
                    let now = Instant::now();
                    state.perf.on_frame(&stats, now);
                    if stats.mode != "noop" && stats.changed_px >= SUBSTANTIAL_PX {
                        last_substantial_change = now;
                    }
                    if let Some(action) = state.screencast.on_frame(
                        encoded_len,
                        decode_total_ms,
                        layers_ms,
                        stats.mode == "noop",
                        stats.changed_px,
                        effective_force_whole,
                        layout_scale,
                        state.zoom_pct,
                        now,
                    ) {
                        if state.show_perf_bar {
                            state.perf.invalidate_ui();
                            state.ui_dirty = true;
                        }
                        if let Some(sid) = state.tabs.active_session_id() {
                            match action {
                                ScreencastAction::RestartScreencast => {
                                    let _ = start_screencast(
                                        &mut chrome,
                                        sid,
                                        term_size,
                                        vp_rows,
                                        layout_scale,
                                        state.zoom_pct,
                                        &state.screencast,
                                    );
                                }
                                ScreencastAction::UpdateMetricsAndScreencast => {
                                    let _ = resize_viewport_zoomed(
                                        &mut chrome,
                                        sid,
                                        term_size,
                                        vp_rows,
                                        layout_scale,
                                        state.zoom_pct,
                                        &state.screencast,
                                        &mut window_tracker,
                                    );
                                }
                            }
                        }
                    }
                }
            } else if !decoder.is_busy() {
                if state
                    .screencast
                    .maybe_idle_upgrade(last_scroll_input, effective_force_whole, Instant::now())
                    .is_some()
                {
                    if state.show_perf_bar {
                        state.perf.invalidate_ui();
                        state.ui_dirty = true;
                    }
                    if let Some(sid) = state.tabs.active_session_id() {
                        let _ = start_screencast(
                            &mut chrome,
                            sid,
                            term_size,
                            vp_rows,
                            layout_scale,
                            state.zoom_pct,
                            &state.screencast,
                        );
                    }
                }
                let idle_start = Instant::now();
                let before = frame_buf.len();
                if layers.maybe_idle_flatten(row_offset, &mut local_tx, &mut frame_buf) {
                    state.perf.on_idle_flatten(layers.placed_count());
                    if state.show_perf_bar {
                        state.ui_dirty = true;
                    }
                    if crate::trace::is_enabled() {
                        crate::trace::log(
                            "idle_flatten",
                            json!({
                                "ms": (idle_start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0,
                                "bytes_out": frame_buf.len().saturating_sub(before),
                            }),
                        );
                    }
                }
            }
        }

        if let Overlay::Picker(ref mut picker) = state.overlay {
            let area = Rect::new(0, 0, term_size.cols, term_size.rows);
            picker.update_preview(area, &mut local_tx, &mut frame_buf);
        }

        if let Some(edit_kind) = state.pending_editor.take() {
            input_paused.store(true, Ordering::Release);
            let pause_deadline = Instant::now() + Duration::from_millis(120);
            while !input_is_paused.load(Ordering::Acquire) && Instant::now() < pause_deadline {
                thread::sleep(Duration::from_millis(5));
            }
            let writer_deadline = Instant::now() + Duration::from_millis(200);
            while !writer.is_idle() && Instant::now() < writer_deadline {
                thread::sleep(Duration::from_millis(5));
            }
            raw_tty.suspend_for_child();
            let res: Result<Option<(String, String)>, String> = match edit_kind {
                PendingEditor::Reader => {
                    if let Overlay::Reader(ref r) = state.overlay {
                        r.open_in_editor(state.config.browser.editor.as_deref())
                            .map(|()| None)
                    } else {
                        Ok(None)
                    }
                }
                PendingEditor::Input { kind, value } => reader::edit_in_external_editor(
                    &value,
                    "txt",
                    state.config.browser.editor.as_deref(),
                )
                .map(|new_val| {
                    let cleaned = if kind == "input" {
                        new_val
                            .trim_end_matches("\r\n")
                            .trim_end_matches('\n')
                            .to_string()
                    } else {
                        new_val
                    };
                    Some((kind, cleaned))
                }),
            };
            let _ = raw_tty.resume_from_child(caps.pixel_mouse);
            input_paused.store(false, Ordering::Release);
            let _ = terminal.clear();
            let mut reset_buf = Vec::new();
            layers.reset(&mut reset_buf);
            state.hint_overlay.invalidate();
            if !reset_buf.is_empty() {
                writer.submit(reset_buf);
            }
            match res {
                Ok(Some((_, new_val))) => {
                    if let Some(sid) = state.tabs.active_session_id() {
                        let expr = write_active_input_js(&new_val);
                        let _ = chrome.send(
                            "Runtime.evaluate",
                            json!({ "expression": expr }),
                            Some(sid),
                        );
                        state.set_notice("Updated input from $EDITOR");
                    }
                }
                Ok(None) => {}
                Err(err) => state.set_notice(err),
            }
            state.ui_dirty = true;
            continue;
        }

        if state.show_perf_bar && state.perf.tick(Instant::now()) {
            state.ui_dirty = true;
        }

        if state.ui_dirty {
            draw_ui(&mut terminal, &mut state, layout_scale);
            frame_buf.extend_from_slice(&terminal.backend_mut().take_bytes());
            let active_hints = if matches!(state.overlay, Overlay::None) {
                state
                    .hints
                    .as_ref()
                    .or_else(|| state.jump.as_ref().and_then(|j| j.hints.as_ref()))
            } else {
                None
            };
            let mut hint_overlay = std::mem::take(&mut state.hint_overlay);
            hint_overlay.sync(active_hints, term_size, &mut frame_buf);
            state.hint_overlay = hint_overlay;
            state.ui_dirty = false;
        }

        if !frame_buf.is_empty() {
            writer.submit(frame_buf);
        }

        if let Some(loaded_at) = state.pending_load_check {
            if focused
                && loaded_at.elapsed() >= Duration::from_millis(1500)
                && state.last_cdp_frame_at < loaded_at
            {
                state.pending_load_check = None;
                if let Some(sid) = state.tabs.active_session_id() {
                    let _ = start_screencast(
                        &mut chrome,
                        sid,
                        term_size,
                        vp_rows,
                        layout_scale,
                        state.zoom_pct,
                        &state.screencast,
                    );
                }
            }
        }

        if let Some(sid) = state.tabs.active_session_id() {
            let now = Instant::now();
            let overlay_open = !matches!(state.overlay, Overlay::None);
            let (ack_interval, cooldown) = state.screencast.ack_pacing(
                focused,
                overlay_open,
                last_activity,
                last_substantial_change,
                now,
            );
            if writer.is_idle()
                && !decoder.is_busy()
                && state.ready_frame.is_none()
                && !chrome.ack_queue.is_empty()
                && now.saturating_duration_since(last_ack) >= ack_interval
                && now.saturating_duration_since(state.screencast.last_frame_done_at) >= cooldown
            {
                if let Ok(true) = chrome.ack_one_for_session(sid) {
                    state.screencast.on_ack_sent(now);
                    if crate::trace::is_enabled() {
                        crate::trace::log(
                            "ack",
                            json!({
                                "count": 1,
                                "interval_ms": ack_interval.as_millis() as u64,
                                "cooldown_ms": cooldown.as_millis() as u64,
                                "chrome_ms": (state.screencast.chrome_frame_ms_ewma * 100.0).round() / 100.0,
                                "cdp_rtt_ms": (state.screencast.cdp_rtt_ms_ewma * 100.0).round() / 100.0,
                            }),
                        );
                    }
                }
                last_ack = now;
            }
        }

        if tty::take_resized() || last_resize_poll.elapsed() >= Duration::from_millis(100) {
            last_resize_poll = Instant::now();
            if let Ok(new_size) = TermSize::poll_ioctl(cached_cell_px) {
                if new_size != term_size {
                    term_size = new_size;
                    cached_cell_px = term_size.cell_px();
                    if args.config.display.scale.as_option().is_none() {
                        layout_scale =
                            cli::resolve_default_scale(cached_cell_px.0, cached_cell_px.1);
                    }
                    terminal.backend_mut().resize(
                        term_size.cols,
                        term_size.rows,
                        term_size.width_px,
                        term_size.height_px,
                    );
                    let _ = terminal.autoresize();
                    let mut out = Vec::new();
                    reset_viewport_graphics(
                        &mut state,
                        &mut layers,
                        term_size,
                        layout_scale,
                        &mut out,
                    );
                    decoder.clear_pending();
                    state.ui_dirty = true;
                    if !out.is_empty() {
                        writer.submit(out);
                    }
                    // Debounce Chrome window + viewport resize so drag-resizing
                    // sends one clean update after the terminal settles.
                    state.pending_resize = Some(Instant::now() + Duration::from_millis(120));
                }
            }
        }

        if let Some(deadline) = state.pending_resize {
            if Instant::now() >= deadline {
                state.pending_resize = None;
                if let Some(sid) = state.tabs.active_session_id() {
                    let vp_rows = state.viewport_rows(term_size.rows);
                    let (_, cell_h) = term_size.cell_px();
                    let vp_height_px = (vp_rows as u32) * (cell_h as u32);
                    let (css_w, css_h) = zoomed_css_dims(
                        term_size.width_px,
                        vp_height_px,
                        layout_scale,
                        state.zoom_pct,
                    );
                    if crate::trace::is_enabled() {
                        crate::trace::log(
                            "resize",
                            json!({
                                "cols": term_size.cols,
                                "rows": term_size.rows,
                                "width_px": term_size.width_px,
                                "height_px": term_size.height_px,
                                "css_w": css_w,
                                "css_h": css_h,
                                "layout_scale": layout_scale,
                                "render_dpr": state.screencast.render_dpr(layout_scale, state.zoom_pct),
                            }),
                        );
                    }
                    let _ = resize_viewport_zoomed(
                        &mut chrome,
                        sid,
                        term_size,
                        vp_rows,
                        layout_scale,
                        state.zoom_pct,
                        &state.screencast,
                        &mut window_tracker,
                    );
                }
            }
        }
    }

    chrome.shutdown();
    decoder.shutdown();
    writer.shutdown();
    crate::trace::flush();
    drop(raw_tty);
    if state.launch_chrome_on_exit {
        let sock = profile::socket_path(&profile_dir);
        let singleton = profile_dir.join("SingletonLock");
        let deadline = Instant::now() + Duration::from_secs(5);
        while (sock.exists() || singleton.symlink_metadata().is_ok()) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(30));
        }
        if sock.exists() {
            eprintln!("chrominal: another chrominal window is still using this profile; close other windows before running :chrome");
        } else {
            let url = state.active_url().to_string();
            chrome::launch_gui(&chrome_bin, &profile_dir, Some(&url))?;
        }
    }
    Ok(())
}
