use ratatui::layout::Rect;
use serde_json::{json, Value};

use super::mouse::mouse_to_cell;
use super::picker::handle_cookies_command;
use super::state::{AppState, PendingEditor};
use super::ui::{emit_osc52, navigate_url, run_window_find, trigger_reader};
use super::viewport::{
    effective_scale, reset_viewport_graphics, resize_viewport_zoomed, send_stuck_probe,
};
use crate::engine::host::ChromeClient;
use crate::engine::window::WindowTracker;
use crate::input::keymap;
use crate::input::mode::Overlay;
use crate::profile;
use crate::term::input::{KeyCode, KeyEvent, MouseEvent, MouseKind};
use crate::term::layers::Layers;
use crate::term::size::TermSize;
use crate::ui::context_menu::{ContextMenuAction, ContextMenuState};
use crate::ui::dialog::DialogState;
use crate::ui::picker::PickerState;
use crate::ui::prompt::PromptKind;
use crate::ui::reader;

pub(super) fn handle_reader_key(
    state: &mut AppState,
    key: &KeyEvent,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    extra_out: &mut Vec<u8>,
) {
    state.ui_dirty = true;
    let page_h = term_size.rows.saturating_sub(2).max(1) as usize;
    let half = (page_h / 2).max(1) as isize;

    match (&key.code, key.mods.ctrl) {
        (KeyCode::Esc, _) | (KeyCode::Char('q'), false) => {
            let pos = match std::mem::replace(&mut state.overlay, Overlay::None) {
                Overlay::Reader(r) => Some(r.capture_position(page_h)),
                other => {
                    state.overlay = other;
                    None
                }
            };
            if let (Some(pos), Some(sid)) = (pos, state.tabs.active_session_id()) {
                let expr = reader::sync_page_scroll_js(&pos);
                let _ = chrome.send("Runtime.evaluate", json!({ "expression": expr }), Some(sid));
            }
        }
        (KeyCode::Char('j'), false) | (KeyCode::Down, _) => {
            if let Overlay::Reader(ref mut r) = state.overlay {
                r.scroll_by(1, page_h);
            }
        }
        (KeyCode::Char('k'), false) | (KeyCode::Up, _) => {
            if let Overlay::Reader(ref mut r) = state.overlay {
                r.scroll_by(-1, page_h);
            }
        }
        (KeyCode::Char('d'), _) | (KeyCode::PageDown, _) => {
            if let Overlay::Reader(ref mut r) = state.overlay {
                r.scroll_by(half, page_h);
            }
        }
        (KeyCode::Char('u'), _) | (KeyCode::PageUp, _) => {
            if let Overlay::Reader(ref mut r) = state.overlay {
                r.scroll_by(-half, page_h);
            }
        }
        (KeyCode::Char('g'), false) | (KeyCode::Home, _) => {
            if let Overlay::Reader(ref mut r) = state.overlay {
                r.scroll_top();
            }
        }
        (KeyCode::Char('G'), false) | (KeyCode::End, _) => {
            if let Overlay::Reader(ref mut r) = state.overlay {
                r.scroll_bottom(page_h);
            }
        }
        (KeyCode::Char('/'), false) => {
            if let Overlay::Reader(r) = std::mem::replace(&mut state.overlay, Overlay::None) {
                state.suspended_reader = Some(r);
                state.live_search_active = true;
                state.live_search_gen = state.live_search_gen.wrapping_add(1);
                state.open_picker_new_tab = None;
                state.overlay = Overlay::Picker(
                    PickerState::new("Find in Reader", Vec::new())
                        .with_compact_list()
                        .with_preview_highlight(),
                );
            }
        }
        (KeyCode::Char('n'), false) => {
            if let Overlay::Reader(ref mut r) = state.overlay {
                if !r.jump_search(false, page_h) {
                    state.set_notice("Pattern not found");
                }
            }
        }
        (KeyCode::Char('N'), false) => {
            if let Overlay::Reader(ref mut r) = state.overlay {
                if !r.jump_search(true, page_h) {
                    state.set_notice("Pattern not found");
                }
            }
        }
        (KeyCode::Char('y'), false) => {
            let md = if let Overlay::Reader(ref r) = state.overlay {
                Some(r.article.markdown.clone())
            } else {
                None
            };
            if let Some(md) = md {
                emit_osc52(extra_out, &md);
                state.last_yank = Some(md);
                state.set_notice("Copied article markdown");
            }
        }
        (KeyCode::Tab, false) => {
            // Switch from ratatui text reader to in-page Readability overlay.
            let switch = match std::mem::replace(&mut state.overlay, Overlay::None) {
                Overlay::Reader(r) => {
                    let pos = r.capture_position(page_h);
                    Some((r.article, pos))
                }
                other => {
                    state.overlay = other;
                    None
                }
            };
            if let (Some((art, pos)), Some(sid)) = (switch, state.tabs.active_session_id()) {
                let expr = reader::reader_overlay_mount_js(&art, Some(&pos));
                let _ = chrome.send("Runtime.evaluate", json!({ "expression": expr }), Some(sid));
                state.reader_overlay_active = true;
                state.set_notice("Reader overlay (gr: exit, gR: text reader)");
            }
        }
        (KeyCode::Char('g'), true) => {
            state.pending_editor = Some(PendingEditor::Reader);
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_prompt_key(
    state: &mut AppState,
    key: &KeyEvent,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    wt: &mut WindowTracker,
    layers: &mut Layers,
    extra_out: &mut Vec<u8>,
) {
    let Overlay::Prompt(ref mut prompt) = state.overlay else {
        return;
    };
    state.ui_dirty = true;

    match (&key.code, key.mods.ctrl) {
        (KeyCode::Esc, _) => state.overlay = Overlay::None,
        (KeyCode::Enter, _) => {
            let kind = prompt.kind;
            let text = prompt.text.clone();
            state.overlay = Overlay::None;
            submit_prompt(
                state, kind, &text, chrome, term_size, scale, wt, layers, extra_out,
            );
        }
        (KeyCode::Backspace, _) => prompt.backspace(),
        (KeyCode::Delete, _) => prompt.delete(),
        (KeyCode::Left, _) => prompt.move_left(),
        (KeyCode::Right, _) => prompt.move_right(),
        (KeyCode::Home, _) => prompt.move_home(),
        (KeyCode::End, _) => prompt.move_end(),
        (KeyCode::Char('a'), true) => prompt.move_home(),
        (KeyCode::Char('e'), true) => prompt.move_end(),
        (KeyCode::Char('u'), true) => prompt.kill_to_start(),
        (KeyCode::Char('w'), true) => prompt.delete_word_back(),
        (KeyCode::Char('c'), true) => state.overlay = Overlay::None,
        (KeyCode::Char(ch), false) if !key.mods.alt => prompt.insert_char(*ch),
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn submit_prompt(
    state: &mut AppState,
    kind: PromptKind,
    text: &str,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    wt: &mut WindowTracker,
    layers: &mut Layers,
    extra_out: &mut Vec<u8>,
) {
    let sid = state.tabs.active_session_id().map(str::to_string);
    match kind {
        PromptKind::OpenCurrent => {
            send_stuck_probe(state, chrome);
            let url = keymap::normalize_url(text);
            navigate_url(chrome, sid.as_deref(), &url, false);
            if let Some(t) = state.tabs.active_mut() {
                t.url = url;
                t.loading = true;
            }
        }
        PromptKind::OpenNewTab => {
            let url = keymap::normalize_url(text);
            navigate_url(chrome, sid.as_deref(), &url, true);
        }
        PromptKind::FindForward | PromptKind::FindBackward => {
            if !text.is_empty() {
                state.last_search = text.to_string();
                run_window_find(
                    chrome,
                    sid.as_deref(),
                    text,
                    kind == PromptKind::FindBackward,
                );
            }
        }
        PromptKind::Command => {
            let mut parts = text.trim().splitn(2, char::is_whitespace);
            let cmd = parts.next().unwrap_or("");
            let arg = parts.next().unwrap_or("").trim();
            match cmd {
                "q" | "quit" => state.quit = true,
                "open" | "o" if !arg.is_empty() => {
                    send_stuck_probe(state, chrome);
                    let url = keymap::normalize_url(arg);
                    navigate_url(chrome, sid.as_deref(), &url, false);
                    if let Some(t) = state.tabs.active_mut() {
                        t.url = url;
                        t.loading = true;
                    }
                }
                "tabnew" | "t" => {
                    let url = if arg.is_empty() {
                        "about:blank".to_string()
                    } else {
                        keymap::normalize_url(arg)
                    };
                    navigate_url(chrome, sid.as_deref(), &url, true);
                }
                "reload" | "r" => {
                    send_stuck_probe(state, chrome);
                    if let Some(ref s) = sid {
                        let _ = chrome.send("Page.reload", json!({}), Some(s));
                    }
                }
                "reader" => {
                    let text_mode = matches!(arg.trim(), "text" | "tui" | "md");
                    trigger_reader(state, chrome, text_mode);
                }
                "bm" | "bookmark" => {
                    let title = state.active_title().to_string();
                    let url = state.active_url().to_string();
                    match profile::toggle_bookmark(&state.profile_dir, &title, &url) {
                        Ok(true) => state.set_notice("Bookmarked"),
                        Ok(false) => state.set_notice("Removed bookmark"),
                        Err(e) => state.set_notice(e),
                    }
                }
                "cookies" => {
                    handle_cookies_command(state, chrome, arg);
                }
                "chrome" => {
                    state.overlay = Overlay::Dialog(DialogState::new(
                        "chrome_launch".to_string(),
                        "This will close chrominal and open a real Chrome window using this profile. Make sure no other chrominal instance is running.".to_string(),
                        String::new(),
                    ));
                }
                "topbar" => {
                    state.show_top_bar = !state.show_top_bar;
                    reset_viewport_graphics(state, layers, term_size, scale, extra_out);
                    if let Some(ref s) = sid {
                        let _ = resize_viewport_zoomed(
                            chrome,
                            s,
                            term_size,
                            state.viewport_rows(term_size.rows),
                            scale,
                            state.zoom_pct,
                            &state.screencast,
                            wt,
                        );
                    }
                }
                "help" => {
                    state.overlay = Overlay::Help;
                    state.ui_dirty = true;
                }
                "" => {}
                other => state.set_notice(format!("Unknown command: :{other}")),
            }
        }
    }
}

pub(super) fn open_context_menu(
    state: &mut AppState,
    payload: &str,
    term_size: TermSize,
    scale: f64,
) {
    let v: Value = serde_json::from_str(payload).unwrap_or(Value::Null);
    let css_x = v.get("x").and_then(|n| n.as_f64()).unwrap_or(0.0);
    let css_y = v.get("y").and_then(|n| n.as_f64()).unwrap_or(0.0);
    let (cw, ch) = term_size.cell_px();
    let eff = effective_scale(scale, state.zoom_pct);
    let col = ((css_x * eff).round().max(0.0) as u32 / cw.max(1) as u32) as u16;
    let row =
        state.row_offset() + ((css_y * eff).round().max(0.0) as u32 / ch.max(1) as u32) as u16;
    let menu = ContextMenuState::from_payload(payload, col, row, state.active_url());
    state.click_tracker.reset();
    state.overlay = Overlay::ContextMenu(menu);
    state.ui_dirty = true;
}

pub(super) fn handle_context_menu_key(
    state: &mut AppState,
    key: &KeyEvent,
    chrome: &mut ChromeClient,
    extra_out: &mut Vec<u8>,
) {
    state.ui_dirty = true;
    match (&key.code, key.mods.ctrl) {
        (KeyCode::Esc, _) | (KeyCode::Char('q'), false) => state.overlay = Overlay::None,
        (KeyCode::Down, _) | (KeyCode::Char('j'), false) | (KeyCode::Char('n'), true) => {
            if let Overlay::ContextMenu(ref mut menu) = state.overlay {
                menu.move_down();
            }
        }
        (KeyCode::Up, _) | (KeyCode::Char('k'), false) | (KeyCode::Char('p'), true) => {
            if let Overlay::ContextMenu(ref mut menu) = state.overlay {
                menu.move_up();
            }
        }
        (KeyCode::Enter, _) | (KeyCode::Char(' '), false) => {
            let action = match &state.overlay {
                Overlay::ContextMenu(menu) => menu.selected_action(),
                _ => None,
            };
            state.overlay = Overlay::None;
            if let Some(act) = action {
                execute_context_menu_action(state, act, chrome, extra_out);
            }
        }
        _ => {}
    }
}

pub(super) fn handle_context_menu_mouse(
    state: &mut AppState,
    m: &MouseEvent,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    pixel_mouse: bool,
    extra_out: &mut Vec<u8>,
) {
    let area = Rect::new(0, 0, term_size.cols, term_size.rows);
    let (col, row) = mouse_to_cell(m.x, m.y, term_size, pixel_mouse);
    match m.kind {
        MouseKind::Move(_) => {
            if let Overlay::ContextMenu(ref mut menu) = state.overlay {
                if let Some(idx) = menu.hit_test(area, col, row) {
                    if menu.selected != idx {
                        menu.selected = idx;
                        state.ui_dirty = true;
                    }
                }
            }
        }
        MouseKind::Down(0) => {
            let action = match &state.overlay {
                Overlay::ContextMenu(menu) => menu
                    .hit_test(area, col, row)
                    .and_then(|idx| menu.items.get(idx))
                    .map(|item| item.action.clone()),
                _ => None,
            };
            state.overlay = Overlay::None;
            state.ui_dirty = true;
            if let Some(act) = action {
                execute_context_menu_action(state, act, chrome, extra_out);
            }
        }
        MouseKind::Down(_) => {
            state.overlay = Overlay::None;
            state.ui_dirty = true;
        }
        _ => {}
    }
}

pub(super) fn execute_context_menu_action(
    state: &mut AppState,
    action: ContextMenuAction,
    chrome: &mut ChromeClient,
    extra_out: &mut Vec<u8>,
) {
    let sid = state.tabs.active_session_id().map(str::to_string);
    match action {
        ContextMenuAction::OpenLinkNewTab(url) => {
            navigate_url(chrome, sid.as_deref(), &url, true);
        }
        ContextMenuAction::CopyText { notice, text } => {
            emit_osc52(extra_out, &text);
            state.last_yank = Some(text);
            state.set_notice(notice);
        }
        ContextMenuAction::Back => {
            send_stuck_probe(state, chrome);
            if let Some(ref s) = sid {
                let _ = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": "history.back()" }),
                    Some(s),
                );
            }
        }
        ContextMenuAction::Forward => {
            send_stuck_probe(state, chrome);
            if let Some(ref s) = sid {
                let _ = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": "history.forward()" }),
                    Some(s),
                );
            }
        }
        ContextMenuAction::Reload => {
            send_stuck_probe(state, chrome);
            if let Some(ref s) = sid {
                let _ = chrome.send("Page.reload", json!({ "ignoreCache": false }), Some(s));
                if let Some(t) = state.tabs.active_mut() {
                    t.loading = true;
                }
            }
        }
    }
}

pub(super) fn handle_dialog_key(state: &mut AppState, key: &KeyEvent, chrome: &mut ChromeClient) {
    state.ui_dirty = true;
    let is_chrome_confirm = matches!(state.overlay, Overlay::Dialog(ref d) if d.is_chrome_launch());
    if is_chrome_confirm {
        match key.code {
            KeyCode::Enter => {
                state.overlay = Overlay::None;
                state.launch_chrome_on_exit = true;
                state.quit = true;
            }
            KeyCode::Esc => {
                state.overlay = Overlay::None;
            }
            _ => {}
        }
        return;
    }
    match key.code {
        KeyCode::Enter => {
            let prompt_text = if let Overlay::Dialog(ref d) = state.overlay {
                if d.is_prompt() {
                    Some(d.prompt_text.clone())
                } else {
                    None
                }
            } else {
                None
            };
            state.overlay = Overlay::None;
            if let Some(sid) = state.tabs.active_session_id() {
                let mut params = json!({ "accept": true });
                if let Some(pt) = prompt_text {
                    params["promptText"] = Value::String(pt);
                }
                let _ = chrome.send("Page.handleJavaScriptDialog", params, Some(sid));
            }
        }
        KeyCode::Esc => {
            state.overlay = Overlay::None;
            if let Some(sid) = state.tabs.active_session_id() {
                let _ = chrome.send(
                    "Page.handleJavaScriptDialog",
                    json!({ "accept": false }),
                    Some(sid),
                );
            }
        }
        KeyCode::Backspace => {
            if let Overlay::Dialog(ref mut d) = state.overlay {
                if d.is_prompt() {
                    d.prompt_text.pop();
                }
            }
        }
        KeyCode::Char(ch) if !key.mods.ctrl && !key.mods.alt => {
            if let Overlay::Dialog(ref mut d) = state.overlay {
                if d.is_prompt() {
                    d.prompt_text.push(ch);
                }
            }
        }
        _ => {}
    }
}
