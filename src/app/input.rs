use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::thread;
use std::time::Duration;

use serde_json::json;

use super::commands::execute_command;
use super::modes::{handle_caret_key, handle_hints_key, handle_jump_key, handle_pointer_key};
use super::overlays::{
    handle_context_menu_key, handle_dialog_key, handle_prompt_key, handle_reader_key,
};
use super::picker::handle_picker_key;
use super::state::{AppEvent, AppState, EvalKind};
use super::ui::{refresh_live_search_picker, READ_ACTIVE_INPUT_JS};
use crate::engine::cdp::{self, FrameDecoder};
use crate::engine::host::ChromeClient;
use crate::engine::window::WindowTracker;
use crate::input::commands::CommandId;
use crate::input::mode::{Mode, Overlay};
use crate::term::input::{InputParser, KeyEvent};
use crate::term::layers::Layers;
use crate::term::size::TermSize;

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
        Overlay::Help(_) => {
            super::overlays::handle_help_key(state, key);
            return;
        }
        Overlay::None => {}
    }

    match state.mode {
        Mode::Browser => {
            let ctx = state.context();
            if let Some(cmd) = state.keymap.handle_key(key, &ctx) {
                if cmd.command == CommandId::ExitMode {
                    state.keymap.clear();
                    state.mode = Mode::Normal;
                    state.ui_dirty = true;
                    return;
                }
            }
            if let Some(sid) = state.tabs.active_session_id() {
                let _ = chrome.dispatch_key_event(sid, key);
            }
        }
        Mode::Insert => {
            let ctx = state.context();
            if let Some(cmd) = state.keymap.handle_key(key, &ctx) {
                match cmd.command {
                    CommandId::ExitMode => {
                        state.keymap.clear();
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
                    CommandId::OpenExternalEditor => {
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
                    _ => {}
                }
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
        Mode::Pointer => {
            handle_pointer_key(state, key, chrome, term_size, scale, extra_out);
        }
        Mode::Caret => {
            handle_caret_key(state, key, chrome, term_size, scale, extra_out);
        }
        Mode::Normal => {
            let ctx = state.context();
            let resolved = state.keymap.handle_key(key, &ctx);
            state.ui_dirty = true;
            if let Some(cmd) = resolved {
                execute_command(
                    state,
                    cmd.command,
                    &cmd.args,
                    cmd.count,
                    chrome,
                    term_size,
                    scale,
                    wt,
                    layers,
                    extra_out,
                );
            }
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
