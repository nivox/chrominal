use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;

use super::modes::{
    handle_caret_key, handle_hints_key, handle_jump_key, handle_visual_key, seed_cursor_from_mouse,
    snap_caret_at, snap_caret_to_active_selection, update_link_jump_highlights,
};
use super::overlays::{
    handle_context_menu_key, handle_dialog_key, handle_prompt_key, handle_reader_key,
};
use super::picker::handle_picker_key;
use super::state::{AppEvent, AppState, EvalKind, JumpDest, JumpSession};
use super::ui::{
    emit_osc52, open_bookmark_picker, open_tab_picker, refresh_live_search_picker, run_window_find,
    trigger_reader, CHECK_ACTIVE_EDITABLE_JS, READ_ACTIVE_INPUT_JS,
};
use super::viewport::{
    activate_current_tab_screencast, apply_zoom, effective_scale, send_stuck_probe, step_zoom,
    switch_to_tab,
};
use crate::engine::cdp::{self, FrameDecoder};
use crate::engine::host::ChromeClient;
use crate::engine::window::WindowTracker;
use crate::hints;
use crate::input::keymap::Action;
use crate::input::mode::{Mode, Overlay};
use crate::term::input::{InputParser, KeyCode, KeyEvent};
use crate::term::layers::Layers;
use crate::term::size::TermSize;
use crate::ui::picker::PickerState;
use crate::ui::prompt::{PromptKind, PromptState};
use crate::ui::reader::{self};

pub(super) fn spawn_cdp_reader<R: std::io::Read + Send + 'static>(
    mut cdp_reader: R,
    tx: mpsc::Sender<AppEvent>,
) {
    thread::spawn(move || {
        let mut decoder = FrameDecoder::default();
        let mut buf = [0u8; 65536];
        loop {
            match cdp::read_next_chunk(&mut cdp_reader, &mut buf) {
                Ok(0) | Err(_) => {
                    let _ = tx.send(AppEvent::CdpClosed);
                    break;
                }
                Ok(n) => {
                    for val in decoder.push(&buf[..n]).into_iter().flatten() {
                        if tx.send(AppEvent::Cdp(val)).is_err() {
                            return;
                        }
                    }
                }
            }
        }
    });
}

pub(super) fn spawn_input_reader(
    tx: mpsc::Sender<AppEvent>,
    paused: Arc<AtomicBool>,
    is_paused: Arc<AtomicBool>,
) {
    thread::spawn(move || {
        let mut parser = InputParser::new();
        let mut buf = [0u8; 256];
        loop {
            if paused.load(Ordering::Acquire) {
                is_paused.store(true, Ordering::Release);
                thread::sleep(Duration::from_millis(15));
                continue;
            }
            is_paused.store(false, Ordering::Release);
            let timeout = if parser.has_pending_esc() { 20 } else { 50 };
            let mut pfd = libc::pollfd {
                fd: libc::STDIN_FILENO,
                events: libc::POLLIN,
                revents: 0,
            };
            let rc = unsafe { libc::poll(&mut pfd, 1, timeout) };
            if rc > 0 {
                let n = unsafe {
                    libc::read(libc::STDIN_FILENO, buf.as_mut_ptr() as *mut _, buf.len())
                };
                if n <= 0 {
                    break;
                }
                for ev in parser.feed(&buf[..n as usize]) {
                    if tx.send(AppEvent::Term(ev)).is_err() {
                        return;
                    }
                }
            } else if rc == 0 {
                if let Some(ev) = parser.flush_esc() {
                    if tx.send(AppEvent::Term(ev)).is_err() {
                        return;
                    }
                }
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_key(
    state: &mut AppState,
    key: &KeyEvent,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    wt: &mut WindowTracker,
    layers: &mut Layers,
    extra_out: &mut Vec<u8>,
) {
    match state.overlay {
        Overlay::Prompt(_) => {
            handle_prompt_key(state, key, chrome, term_size, scale, wt, layers, extra_out);
            return;
        }
        Overlay::Picker(_) => {
            handle_picker_key(state, key, chrome, term_size, scale, wt, layers, extra_out);
            return;
        }
        Overlay::Dialog(_) => {
            handle_dialog_key(state, key, chrome);
            return;
        }
        Overlay::ContextMenu(_) => {
            handle_context_menu_key(state, key, chrome, extra_out);
            return;
        }
        Overlay::Reader(_) => {
            handle_reader_key(state, key, chrome, term_size, extra_out);
            return;
        }
        Overlay::Help => {
            if matches!(key.code, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q')) {
                state.overlay = Overlay::None;
                state.ui_dirty = true;
            }
            return;
        }
        Overlay::None => {}
    }

    match state.mode {
        Mode::Browser => {
            if key.code == KeyCode::Esc || (key.code == KeyCode::Char(']') && key.mods.ctrl) {
                state.mode = Mode::Normal;
                state.ui_dirty = true;
                return;
            }
            if let Some(sid) = state.tabs.active_session_id() {
                let _ = chrome.dispatch_key_event(sid, key);
            }
        }
        Mode::Insert => {
            if key.code == KeyCode::Esc && !key.mods.shift && !key.mods.ctrl {
                state.mode = Mode::Normal;
                state.ui_dirty = true;
                if let Some(sid) = state.tabs.active_session_id() {
                    let _ = chrome.send(
                        "Runtime.evaluate",
                        json!({ "expression": "document.activeElement && document.activeElement.blur()" }),
                        Some(sid),
                    );
                }
                return;
            }
            if key.code == KeyCode::Char('g') && key.mods.ctrl && !key.mods.alt {
                if let Some(sid) = state.tabs.active_session_id().map(str::to_string) {
                    if let Ok(eid) = chrome.send(
                        "Runtime.evaluate",
                        json!({ "expression": READ_ACTIVE_INPUT_JS, "returnByValue": true }),
                        Some(&sid),
                    ) {
                        state
                            .pending_evals
                            .insert(eid, EvalKind::ReadInputForEditor);
                    }
                }
                return;
            }
            if let Some(sid) = state.tabs.active_session_id() {
                let _ = chrome.dispatch_key_event(sid, key);
            }
        }
        Mode::Hints => {
            handle_hints_key(state, key, chrome, extra_out);
        }
        Mode::Jump => {
            handle_jump_key(state, key, chrome, term_size, scale, extra_out);
        }
        Mode::Visual => {
            handle_visual_key(state, key, chrome, term_size, scale, extra_out);
        }
        Mode::Caret => {
            handle_caret_key(state, key, chrome, term_size, scale, extra_out);
        }
        Mode::Normal => {
            if state.reader_overlay_active && !key.mods.ctrl && !key.mods.alt {
                if key.code == KeyCode::Esc {
                    state.keymap.clear();
                    if let Some(sid) = state.tabs.active_session_id() {
                        let _ = chrome.send(
                            "Runtime.evaluate",
                            json!({ "expression": reader::reader_overlay_remove_js(true) }),
                            Some(sid),
                        );
                    }
                    state.reader_overlay_active = false;
                    state.set_notice("Exited reader mode");
                    state.ui_dirty = true;
                    return;
                }
                if key.code == KeyCode::Tab {
                    state.keymap.clear();
                    if state.last_reader_article.is_some() {
                        if let Some(sid) = state.tabs.active_session_id().map(str::to_string) {
                            if let Ok(eid) = chrome.send(
                                "Runtime.evaluate",
                                json!({
                                    "expression": reader::reader_overlay_remove_js(true),
                                    "returnByValue": true,
                                }),
                                Some(&sid),
                            ) {
                                state
                                    .pending_evals
                                    .insert(eid, EvalKind::ReaderSwitchToText);
                            }
                        }
                        state.reader_overlay_active = false;
                    } else {
                        trigger_reader(state, chrome, true);
                    }
                    state.ui_dirty = true;
                    return;
                }
            }
            let action = state
                .keymap
                .handle_key_with_selection(key, state.has_selection);
            state.ui_dirty = true;
            dispatch_action(
                state, action, chrome, term_size, scale, wt, layers, extra_out,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn dispatch_action(
    state: &mut AppState,
    action: Action,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    wt: &mut WindowTracker,
    layers: &mut Layers,
    extra_out: &mut Vec<u8>,
) {
    let sid = state.tabs.active_session_id().map(str::to_string);
    match action {
        Action::None | Action::ForwardKeyToChrome(_) => {}
        Action::Quit => state.quit = true,
        Action::Scroll { dx, dy } => {
            state.pending_scroll.0 = state.pending_scroll.0.saturating_add(dx);
            state.pending_scroll.1 = state.pending_scroll.1.saturating_add(dy);
        }
        Action::ScrollHalfPage { down } => {
            let factor = effective_scale(scale, state.zoom_pct);
            let half = ((term_size.height_px as f64 / factor) / 2.0)
                .round()
                .max(100.0) as i32;
            let dy = if down { half } else { -half };
            state.pending_scroll.1 = state.pending_scroll.1.saturating_add(dy);
        }
        Action::ScrollTop => {
            if let Some(ref s) = sid {
                let expr = if state.reader_overlay_active {
                    "(() => { const r = document.getElementById('__chrominal_reader'); if (r) r.scrollTop = 0; else window.scrollTo(0, 0); })()"
                } else {
                    "window.scrollTo(0, 0)"
                };
                let _ = chrome.send("Runtime.evaluate", json!({ "expression": expr }), Some(s));
            }
        }
        Action::ScrollBottom => {
            if let Some(ref s) = sid {
                let expr = if state.reader_overlay_active {
                    "(() => { const r = document.getElementById('__chrominal_reader'); if (r) r.scrollTop = r.scrollHeight; else window.scrollTo(0, document.documentElement.scrollHeight); })()"
                } else {
                    "window.scrollTo(0, document.documentElement.scrollHeight)"
                };
                let _ = chrome.send("Runtime.evaluate", json!({ "expression": expr }), Some(s));
            }
        }
        Action::HistoryBack => {
            send_stuck_probe(state, chrome);
            if let Some(ref s) = sid {
                let _ = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": "history.back()" }),
                    Some(s),
                );
            }
        }
        Action::HistoryForward => {
            send_stuck_probe(state, chrome);
            if let Some(ref s) = sid {
                let _ = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": "history.forward()" }),
                    Some(s),
                );
            }
        }
        Action::Reload { bypass_cache } => {
            send_stuck_probe(state, chrome);
            if let Some(ref s) = sid {
                let _ = chrome.send(
                    "Page.reload",
                    json!({ "ignoreCache": bypass_cache }),
                    Some(s),
                );
                if let Some(t) = state.tabs.active_mut() {
                    t.loading = true;
                }
            }
        }
        Action::OpenPrompt(kind) => match kind {
            PromptKind::OpenCurrent => open_bookmark_picker(state, false),
            PromptKind::OpenNewTab => open_bookmark_picker(state, true),
            PromptKind::FindForward => {
                state.live_search_active = true;
                state.live_search_gen = state.live_search_gen.wrapping_add(1);
                state.open_picker_new_tab = None;
                state.overlay = Overlay::Picker(
                    PickerState::new("Find in Page", Vec::new())
                        .with_compact_list()
                        .with_preview_highlight(),
                );
                state.ui_dirty = true;
            }
            other => state.overlay = Overlay::Prompt(PromptState::new(other, "")),
        },
        Action::NewTabPrompt => {
            open_bookmark_picker(state, true);
        }
        Action::CloseTab => {
            if let Some(tab) = state.tabs.active() {
                let tid = tab.target_id.clone();
                let _ = chrome.send("Target.closeTarget", json!({ "targetId": tid }), None);
                state.tabs.remove_tab(state.tabs.active_idx);
                if state.tabs.is_empty() {
                    state.quit = true;
                } else {
                    activate_current_tab_screencast(
                        state, chrome, term_size, scale, wt, layers, extra_out,
                    );
                }
            } else {
                state.quit = true;
            }
        }
        Action::NextTab => {
            if state.tabs.len() > 1 {
                let next = (state.tabs.active_idx + 1) % state.tabs.len();
                switch_to_tab(state, next, chrome, term_size, scale, wt, layers, extra_out);
            }
        }
        Action::PrevTab => {
            if state.tabs.len() > 1 {
                let prev = if state.tabs.active_idx == 0 {
                    state.tabs.len() - 1
                } else {
                    state.tabs.active_idx - 1
                };
                switch_to_tab(state, prev, chrome, term_size, scale, wt, layers, extra_out);
            }
        }
        Action::LastTab => {
            if let Some(old_sid) = state.tabs.active_session_id() {
                let _ = chrome.send("Page.stopScreencast", json!({}), Some(old_sid));
            }
            let prev_idx = state.tabs.active_idx;
            state.tabs.activate_last_used();
            if state.tabs.active_idx != prev_idx {
                activate_current_tab_screencast(
                    state, chrome, term_size, scale, wt, layers, extra_out,
                );
            }
        }
        Action::OpenTabPicker => {
            if let Some((rgb, w, h)) = layers.prev_frame() {
                state.tabs.update_active_thumbnail(rgb, w, h);
            }
            open_tab_picker(state);
        }
        Action::FindNext { backward } => {
            if !state.last_search.is_empty() {
                let q = state.last_search.clone();
                run_window_find(chrome, sid.as_deref(), &q, backward);
            }
        }
        Action::YankUrl => {
            let url = state.active_url().to_string();
            emit_osc52(extra_out, &url);
            state.last_yank = Some(url);
            state.set_notice("Copied URL");
        }
        Action::YankSelection => {
            if let Some(ref s) = sid {
                if let Ok(eid) = chrome.send(
                    "Runtime.evaluate",
                    json!({
                        "expression": "String(window.getSelection() || '')",
                        "returnByValue": true,
                    }),
                    Some(s),
                ) {
                    state.pending_evals.insert(eid, EvalKind::YankUnderCursor);
                }
            }
        }
        Action::OpenClipboard { new_tab } => {
            extra_out.extend_from_slice(b"\x1b]52;c;?\x1b\\");
            state.pending_clip_open = Some((new_tab, Instant::now() + Duration::from_millis(250)));
        }
        Action::EnterInsert => {
            if let Some(ref s) = sid {
                if let Ok(eid) = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": CHECK_ACTIVE_EDITABLE_JS, "returnByValue": true }),
                    Some(s),
                ) {
                    state.pending_evals.insert(eid, EvalKind::CheckInsert);
                }
            }
        }
        Action::EnterBrowser => state.mode = Mode::Browser,
        Action::ExitToNormal { .. } => state.mode = Mode::Normal,
        Action::StartHints { new_tab, yank } => {
            if let Some(ref s) = sid {
                if let Ok(eid) = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": hints::HINTS_QUERY_JS, "returnByValue": true }),
                    Some(s),
                ) {
                    state
                        .pending_evals
                        .insert(eid, EvalKind::Hints { new_tab, yank });
                }
            }
        }
        Action::FocusInput => {
            if let Some(ref s) = sid {
                if let Ok(eid) = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": hints::INPUTS_QUERY_JS, "returnByValue": true }),
                    Some(s),
                ) {
                    state.pending_evals.insert(eid, EvalKind::FocusInput);
                }
            }
        }
        Action::OpenLinkPicker => {
            if let Some(ref s) = sid {
                if let Ok(eid) = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": hints::LINKS_QUERY_JS, "returnByValue": true }),
                    Some(s),
                ) {
                    state.pending_evals.insert(eid, EvalKind::LinkPicker);
                }
            }
        }
        Action::OpenOutlinePicker => {
            if let Some(ref s) = sid {
                if let Ok(eid) = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": hints::OUTLINE_QUERY_JS, "returnByValue": true }),
                    Some(s),
                ) {
                    state.pending_evals.insert(eid, EvalKind::OutlinePicker);
                }
            }
        }
        Action::JumpHeading { backward } => {
            if let Some(ref s) = sid {
                let expr = hints::jump_heading_js(backward);
                let _ = chrome.send("Runtime.evaluate", json!({ "expression": expr }), Some(s));
            }
        }
        Action::JumpToLink { new_tab } => {
            state.jump = Some(JumpSession::new(JumpDest::Link { new_tab }, Mode::Normal));
            state.mode = Mode::Jump;
            update_link_jump_highlights(state, chrome, "");
            state.ui_dirty = true;
        }
        Action::JumpToCaret => {
            state.jump = Some(JumpSession::new(
                JumpDest::Caret {
                    extend_selection: false,
                },
                Mode::Normal,
            ));
            state.mode = Mode::Jump;
            state.ui_dirty = true;
        }
        Action::JumpToVisual => {
            state.jump = Some(JumpSession::new(JumpDest::Visual, Mode::Normal));
            state.mode = Mode::Jump;
            state.ui_dirty = true;
        }
        Action::ToggleReaderOverlay => {
            trigger_reader(state, chrome, false);
        }
        Action::OpenTextReader => {
            trigger_reader(state, chrome, true);
        }
        Action::EnterVisual => {
            seed_cursor_from_mouse(state, term_size, scale);
            state.mode = Mode::Visual;
            state.cursor.anchor = None;
            state.caret_selecting = false;
            let (cw, ch) = term_size.cell_px();
            state.cursor.encode_show(
                cw,
                ch,
                state.row_offset(),
                effective_scale(scale, state.zoom_pct),
                extra_out,
            );
            state.ui_dirty = true;
        }
        Action::EnterCaret => {
            seed_cursor_from_mouse(state, term_size, scale);
            state.mode = Mode::Caret;
            state.cursor.anchor = None;
            state.caret_selecting = false;
            state.caret_keymap.clear();
            if state.has_selection {
                snap_caret_to_active_selection(state, chrome);
            } else {
                snap_caret_at(state, chrome, state.cursor.x, state.cursor.y);
            }
            state.ui_dirty = true;
        }
        Action::ZoomIn => {
            apply_zoom(
                state,
                step_zoom(state.zoom_pct, 1),
                chrome,
                term_size,
                scale,
                wt,
                layers,
                extra_out,
            );
        }
        Action::ZoomOut => {
            apply_zoom(
                state,
                step_zoom(state.zoom_pct, -1),
                chrome,
                term_size,
                scale,
                wt,
                layers,
                extra_out,
            );
        }
        Action::ZoomReset => {
            apply_zoom(state, 100, chrome, term_size, scale, wt, layers, extra_out);
        }
    }
}

pub(super) fn handle_paste(state: &mut AppState, chrome: &mut ChromeClient, text: &str) {
    if let Overlay::Prompt(ref mut prompt) = state.overlay {
        prompt.insert_str(text);
        state.ui_dirty = true;
        return;
    }
    if let Overlay::Picker(ref mut picker) = state.overlay {
        for ch in text.chars() {
            if !ch.is_control() {
                picker.push_char(ch);
            }
        }
        refresh_live_search_picker(state, chrome);
        state.ui_dirty = true;
        return;
    }
    if matches!(state.mode, Mode::Insert | Mode::Browser) {
        if let Some(sid) = state.tabs.active_session_id() {
            let _ = chrome.send("Input.insertText", json!({ "text": text }), Some(sid));
        }
    }
}
