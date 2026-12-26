use ratatui::layout::Rect;
use serde_json::{json, Value};

use super::commands::open_command_picker_with_ctx;
use super::mouse::mouse_to_cell;
use super::state::{AppState, PendingEditor};
use super::ui::{emit_osc52, navigate_url, open_tab_picker, open_url_from_picker, run_window_find};
use super::viewport::{effective_scale, send_stuck_probe};
use crate::engine::host::ChromeClient;
use crate::engine::window::WindowTracker;
use crate::input::caret::parse_caret_motion;
use crate::input::commands::{BindingScope, CommandId};
use crate::input::keymap;
use crate::input::mode::{Overlay, SelectionMode};
use crate::term::input::{KeyCode, KeyEvent, MouseEvent, MouseKind};
use crate::term::layers::Layers;
use crate::term::size::TermSize;
use crate::ui::context_menu::{ContextMenuAction, ContextMenuState};
use crate::ui::picker::PickerState;
use crate::ui::prompt::PromptKind;
use crate::ui::reader::{self, ReaderCaret, ReaderJumpDest, ReaderJumpOutcome, ReaderMode};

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

    let current_mode = match state.overlay {
        Overlay::Reader(ref mut r) => {
            r.ensure_wrapped_default(term_size.cols);
            match r.mode {
                ReaderMode::Jump(_) => 2,
                ReaderMode::Caret(_) => 1,
                ReaderMode::Normal => 0,
            }
        }
        _ => return,
    };

    if current_mode == 2 {
        handle_reader_jump_key(state, key, chrome);
        return;
    }
    if current_mode == 1 {
        handle_reader_caret_key(state, key, chrome, page_h, extra_out);
        return;
    }

    let ctx = state.context();
    let Some(cmd) = state.keymap.handle_key(key, &ctx) else {
        return;
    };
    match cmd.command {
        CommandId::ExitMode => {
            state.keymap.clear();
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
        CommandId::Scroll => {
            let n = cmd.count.max(1) as isize;
            let delta = match cmd.args.as_str() {
                "down" => n,
                "up" => -n,
                _ => return,
            };
            if let Overlay::Reader(ref mut r) = state.overlay {
                r.scroll_by(delta, page_h);
            }
        }
        CommandId::ScrollHalfPage => {
            let delta = if cmd.args == "up" { -half } else { half };
            if let Overlay::Reader(ref mut r) = state.overlay {
                r.scroll_by(delta, page_h);
            }
        }
        CommandId::ScrollTop => {
            if let Overlay::Reader(ref mut r) = state.overlay {
                r.scroll_top();
            }
        }
        CommandId::ScrollBottom => {
            if let Overlay::Reader(ref mut r) = state.overlay {
                r.scroll_bottom(page_h);
            }
        }
        CommandId::LinkJump => {
            state.keymap.clear();
            let new_tab = cmd.args == "new-tab";
            if let Overlay::Reader(ref mut r) = state.overlay {
                r.start_jump(ReaderJumpDest::Link { new_tab }, page_h, false);
            }
        }
        CommandId::JumpToCaret => {
            state.keymap.clear();
            if let Overlay::Reader(ref mut r) = state.overlay {
                r.start_jump(
                    ReaderJumpDest::Caret {
                        selection: SelectionMode::None,
                        extend_selection: false,
                    },
                    page_h,
                    false,
                );
            }
        }
        CommandId::EnterCaret => {
            state.keymap.clear();
            if let Overlay::Reader(ref mut r) = state.overlay {
                r.enter_caret_at_viewport(page_h);
            }
        }
        CommandId::JumpToVisual => {
            state.keymap.clear();
            if let Overlay::Reader(ref mut r) = state.overlay {
                r.start_jump(
                    ReaderJumpDest::Caret {
                        selection: SelectionMode::Char,
                        extend_selection: false,
                    },
                    page_h,
                    false,
                );
            }
        }
        CommandId::JumpToVisualLine => {
            state.keymap.clear();
            if let Overlay::Reader(ref mut r) = state.overlay {
                r.start_jump(
                    ReaderJumpDest::Caret {
                        selection: SelectionMode::Line,
                        extend_selection: false,
                    },
                    page_h,
                    false,
                );
            }
        }
        CommandId::OpenCommandPicker => {
            state.keymap.clear();
            if let Overlay::Reader(r) = std::mem::replace(&mut state.overlay, Overlay::None) {
                state.suspended_reader = Some(r);
                open_command_picker_with_ctx(state, ctx);
            }
        }
        CommandId::TabPicker => {
            state.keymap.clear();
            if let Overlay::Reader(r) = std::mem::replace(&mut state.overlay, Overlay::None) {
                state.suspended_reader = Some(r);
                open_tab_picker(state);
            }
        }
        CommandId::Find => {
            state.keymap.clear();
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
        CommandId::FindNext | CommandId::FindPrev => {
            let backward = cmd.command == CommandId::FindPrev;
            if let Overlay::Reader(ref mut r) = state.overlay {
                if !r.jump_search(backward, page_h) {
                    state.set_notice("Pattern not found");
                }
            }
        }
        CommandId::Yank => {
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
        CommandId::Reader => {
            state.keymap.clear();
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
                let expr = reader::reader_overlay_mount_js(
                    &art,
                    Some(&pos),
                    &state.term_colors,
                    state.config.reader.html_max_width_ch,
                    state.config.reader.html_font_size_px,
                );
                let _ = chrome.send("Runtime.evaluate", json!({ "expression": expr }), Some(sid));
                state.reader_overlay_active = true;
                let exit_k = state
                    .keymap
                    .primary_key(BindingScope::ReaderHtml, CommandId::ExitReaderOverlay, "")
                    .unwrap_or_else(|| "Esc".into());
                let text_k = state
                    .keymap
                    .primary_key(BindingScope::ReaderHtml, CommandId::Reader, "text")
                    .unwrap_or_else(|| "Tab".into());
                state.set_notice(format!(
                    "Reader overlay ({exit_k}: exit, {text_k}: text reader)"
                ));
            }
        }
        CommandId::OpenExternalEditor => {
            state.pending_editor = Some(PendingEditor::Reader);
        }
        _ => {}
    }
}

fn handle_reader_jump_key(state: &mut AppState, key: &KeyEvent, chrome: &mut ChromeClient) {
    let (outcome, return_to_caret) = match state.overlay {
        Overlay::Reader(ref mut r) => {
            let (out, rtc) = match r.mode {
                ReaderMode::Jump(ref mut j) => (
                    j.handle_key(&key.code, key.mods.ctrl, key.mods.alt),
                    j.return_to_caret,
                ),
                _ => return,
            };
            (out, rtc)
        }
        _ => return,
    };

    match outcome {
        ReaderJumpOutcome::Continue => {}
        ReaderJumpOutcome::Cancelled => {
            if let Overlay::Reader(ref mut r) = state.overlay {
                r.restore_after_jump(return_to_caret);
            }
        }
        ReaderJumpOutcome::Notice(msg) => {
            if let Overlay::Reader(ref mut r) = state.overlay {
                r.restore_after_jump(return_to_caret);
            }
            state.set_notice(msg);
        }
        ReaderJumpOutcome::ActivatedLink { url, new_tab } => {
            state.overlay = Overlay::None;
            open_url_from_picker(state, chrome, &url, new_tab);
        }
        ReaderJumpOutcome::ActivatedCaret {
            line,
            col,
            selection,
            extend_selection,
        } => {
            if let Overlay::Reader(ref mut r) = state.overlay {
                let mut caret = if extend_selection {
                    r.saved_caret
                        .take()
                        .unwrap_or_else(|| ReaderCaret::new(line, col))
                } else {
                    r.saved_caret = None;
                    let mut c = ReaderCaret::new(line, col);
                    if selection.is_active() {
                        c.anchor = Some((line, col));
                        c.selection_mode = selection;
                    }
                    c
                };
                caret.line = line;
                caret.col = col;
                caret.desired_col = col;
                r.mode = ReaderMode::Caret(caret);
                state.keymap.clear();
            }
        }
    }
}

fn handle_reader_caret_key(
    state: &mut AppState,
    key: &KeyEvent,
    chrome: &mut ChromeClient,
    page_h: usize,
    extra_out: &mut Vec<u8>,
) {
    let ctx = state.context();
    let Some(cmd) = state.keymap.handle_key(key, &ctx) else {
        return;
    };

    match cmd.command {
        CommandId::ExitMode => {
            if let Overlay::Reader(ref mut r) = state.overlay {
                let clear_only = match r.mode {
                    ReaderMode::Caret(ref mut c) if c.is_selecting() => {
                        c.clear_selection();
                        true
                    }
                    _ => false,
                };
                if !clear_only {
                    state.keymap.clear();
                    r.mode = ReaderMode::Normal;
                }
            }
        }
        CommandId::OpenCommandPicker => {
            state.keymap.clear();
            if let Overlay::Reader(r) = std::mem::replace(&mut state.overlay, Overlay::None) {
                state.suspended_reader = Some(r);
                open_command_picker_with_ctx(state, ctx);
            }
        }
        CommandId::ToggleVisual => {
            if let Overlay::Reader(ref mut r) = state.overlay {
                if let ReaderMode::Caret(ref mut c) = r.mode {
                    c.toggle_visual(SelectionMode::Char);
                }
            }
        }
        CommandId::ToggleVisualLine => {
            if let Overlay::Reader(ref mut r) = state.overlay {
                if let ReaderMode::Caret(ref mut c) = r.mode {
                    c.toggle_visual(SelectionMode::Line);
                }
            }
        }
        CommandId::ModeJump => {
            state.keymap.clear();
            if let Overlay::Reader(ref mut r) = state.overlay {
                let (selection, selecting) = match r.mode {
                    ReaderMode::Caret(ref c) => (c.selection_mode, c.is_selecting()),
                    _ => (SelectionMode::None, false),
                };
                r.start_jump(
                    ReaderJumpDest::Caret {
                        selection,
                        extend_selection: selecting,
                    },
                    page_h,
                    true,
                );
            }
        }
        CommandId::CaretActivate => {
            let new_tab = cmd.args == "new-tab";
            let url = match state.overlay {
                Overlay::Reader(ref r) => match r.mode {
                    ReaderMode::Caret(ref c) => c
                        .link_at_caret(&r.wrapped_lines, &r.links)
                        .map(|l| l.url.clone()),
                    _ => None,
                },
                _ => None,
            };
            if let Some(url) = url {
                state.keymap.clear();
                state.overlay = Overlay::None;
                open_url_from_picker(state, chrome, &url, new_tab);
            }
        }
        CommandId::Yank => {
            let result = match state.overlay {
                Overlay::Reader(ref mut r) => match r.mode {
                    ReaderMode::Caret(ref mut c) => {
                        if let Some(sel) = c.selected_text(&r.wrapped_lines) {
                            c.clear_selection();
                            Some((sel, "Copied selection"))
                        } else {
                            c.link_at_caret(&r.wrapped_lines, &r.links)
                                .map(|l| (l.url.clone(), "Copied link URL"))
                        }
                    }
                    _ => None,
                },
                _ => None,
            };
            if let Some((text, notice)) = result {
                emit_osc52(extra_out, &text);
                state.last_yank = Some(text);
                state.set_notice(notice);
            }
        }
        CommandId::CaretMove => {
            let Some((dir, unit, uses_count)) = parse_caret_motion(&cmd.args) else {
                return;
            };
            let count = if uses_count { cmd.count.max(1) } else { 1 };
            if let Overlay::Reader(ref mut r) = state.overlay {
                let scroll = &mut r.scroll;
                if let ReaderMode::Caret(ref mut c) = r.mode {
                    c.move_caret(&r.wrapped_lines, dir, unit, count);
                    c.ensure_visible(scroll, page_h);
                }
            }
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
    _term_size: TermSize,
    _scale: f64,
    _wt: &mut WindowTracker,
    _layers: &mut Layers,
    _extra_out: &mut Vec<u8>,
) {
    let sid = state.tabs.active_session_id().map(str::to_string);
    match kind {
        PromptKind::OpenCurrent => {
            send_stuck_probe(state, chrome);
            let url = keymap::normalize_url_with(text, &state.config.browser.search_engine);
            navigate_url(chrome, sid.as_deref(), &url, false);
            if let Some(t) = state.tabs.active_mut() {
                t.url = url;
                t.loading = true;
            }
        }
        PromptKind::OpenNewTab => {
            let url = keymap::normalize_url_with(text, &state.config.browser.search_engine);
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

pub(super) fn handle_help_key(state: &mut AppState, key: &KeyEvent) {
    state.ui_dirty = true;
    let Overlay::Help(ref mut h) = state.overlay else {
        return;
    };
    let is_plain_g = matches!(key.code, KeyCode::Char('g'))
        && !key.mods.ctrl
        && !key.mods.alt
        && !key.mods.super_key;
    if !is_plain_g {
        h.pending_g = false;
    }
    match (&key.code, key.mods.ctrl) {
        (KeyCode::Esc, _) | (KeyCode::Char('q'), false) => {
            if let Some(r) = state.suspended_reader.take() {
                state.overlay = Overlay::Reader(r);
            } else {
                state.overlay = Overlay::None;
            }
        }
        (KeyCode::Char('j'), false) | (KeyCode::Down, _) => h.scroll_by(1),
        (KeyCode::Char('k'), false) | (KeyCode::Up, _) => h.scroll_by(-1),
        (KeyCode::Char('d'), true) | (KeyCode::PageDown, _) | (KeyCode::Char(' '), false) => {
            let half = h.half_page();
            h.scroll_by(half);
        }
        (KeyCode::Char('u'), true) | (KeyCode::PageUp, _) => {
            let half = h.half_page();
            h.scroll_by(-half);
        }
        (KeyCode::Home, _) => h.scroll_top(),
        (KeyCode::Char('G'), false) | (KeyCode::End, _) => h.scroll_bottom(),
        (KeyCode::Char('g'), false) => {
            if h.pending_g {
                h.scroll_top();
                h.pending_g = false;
            } else {
                h.pending_g = true;
            }
        }
        _ => {}
    }
}
