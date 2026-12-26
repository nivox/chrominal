use serde_json::json;

use super::state::{AppState, EvalKind, JumpDest, JumpSession};
use super::ui::{emit_osc52, CHECK_ACTIVE_EDITABLE_JS};
use super::viewport::{effective_scale, zoomed_css_dims};
use crate::cli::ClickBehavior;
use crate::engine::host::ChromeClient;
use crate::hints;
use crate::input::caret::{parse_caret_motion, CaretDir, CaretUnit};
use crate::input::commands::CommandId;
use crate::input::mode::{Mode, SelectionMode};
use crate::term::input::{KeyCode, KeyEvent};
use crate::term::size::TermSize;

pub(super) fn handle_jump_key(
    state: &mut AppState,
    key: &KeyEvent,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    extra_out: &mut Vec<u8>,
) {
    state.ui_dirty = true;
    if key.code == KeyCode::Esc {
        if let Some(js) = state.jump.take() {
            clear_jump_highlights(js.dest, state, chrome);
            state.mode = js.return_mode;
        } else {
            state.mode = Mode::Normal;
        }
        return;
    }

    match key.code {
        KeyCode::Backspace => {
            let (dest, became_empty, has_cands) = if let Some(ref mut js) = state.jump {
                js.query.pop();
                let empty = js.query.is_empty();
                if empty {
                    js.candidates = None;
                    js.hints = None;
                    js.gen = js.gen.wrapping_add(1);
                }
                (Some(js.dest), empty, js.candidates.is_some())
            } else {
                (None, false, false)
            };
            if became_empty {
                if let Some(d) = dest {
                    match d {
                        JumpDest::Link { .. } => update_link_jump_highlights(state, chrome, ""),
                        JumpDest::Pointer | JumpDest::Caret { .. } => {
                            clear_text_jump_highlights(state, chrome);
                        }
                    }
                }
            } else if has_cands {
                apply_jump_recompute(state, chrome, term_size, scale, extra_out);
            }
        }
        KeyCode::Char(ch) if !key.mods.ctrl && !key.mods.alt => {
            let ch_lower = ch.to_ascii_lowercase();
            // If 1-char conflict-free hints are visible and this key matches a hint label,
            // activate that target immediately (labels never collide with successor chars).
            let hint_hit = state.jump.as_ref().and_then(|js| {
                js.hints.as_ref().and_then(|hs| {
                    hs.targets
                        .iter()
                        .find(|t| t.label.len() == 1 && t.label.starts_with(ch_lower))
                        .cloned()
                })
            });
            if let Some(target) = hint_hit {
                if let Some(js) = state.jump.take() {
                    complete_text_jump(
                        state, js.dest, &target, chrome, term_size, scale, extra_out,
                    );
                }
                return;
            }

            let mut fetch_first: Option<(String, JumpDest, u64)> = None;
            let mut has_cands = false;
            if let Some(ref mut js) = state.jump {
                let was_empty = js.query.is_empty();
                js.query.push(ch_lower);
                if was_empty {
                    js.gen = js.gen.wrapping_add(1);
                    fetch_first = Some((js.query.clone(), js.dest, js.gen));
                } else {
                    has_cands = js.candidates.is_some();
                }
            }
            if let Some((q, dest, gen)) = fetch_first {
                if matches!(dest, JumpDest::Link { .. }) {
                    update_link_jump_highlights(state, chrome, &q);
                }
                if let Some(sid) = state.tabs.active_session_id().map(str::to_string) {
                    let expr = match dest {
                        JumpDest::Link { .. } => hints::link_jump_query_js(&q),
                        JumpDest::Pointer | JumpDest::Caret { .. } => hints::text_jump_query_js(&q),
                    };
                    if let Ok(eid) = chrome.send(
                        "Runtime.evaluate",
                        json!({ "expression": expr, "returnByValue": true }),
                        Some(&sid),
                    ) {
                        state.pending_evals.insert(eid, EvalKind::TextJump { gen });
                    }
                }
            } else if has_cands {
                apply_jump_recompute(state, chrome, term_size, scale, extra_out);
            }
        }
        _ => {}
    }
}

pub(super) fn apply_jump_recompute(
    state: &mut AppState,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    extra_out: &mut Vec<u8>,
) {
    let (cw, ch) = term_size.cell_px();
    let grid = hints::GridMetrics {
        cell_w: cw,
        cell_h: ch,
        row_offset: state.row_offset(),
        cols: term_size.cols,
        rows: term_size.rows,
        scale: effective_scale(scale, state.zoom_pct),
        hint_scale: state.hint_scale,
    };
    let result = {
        let Some(ref js) = state.jump else {
            return;
        };
        let Some(ref cands) = js.candidates else {
            return;
        };
        hints::compute_jump_hints(cands, &js.query, js.scroll_x, js.scroll_y, grid)
    };
    match result {
        hints::JumpMatchResult::NoMatches => {
            if let Some(js) = state.jump.take() {
                clear_jump_highlights(js.dest, state, chrome);
                state.mode = js.return_mode;
                state.set_notice(format!("No matches for '{}'", js.query));
            }
        }
        hints::JumpMatchResult::Single(target) => {
            if let Some(js) = state.jump.take() {
                complete_text_jump(state, js.dest, &target, chrome, term_size, scale, extra_out);
            }
        }
        hints::JumpMatchResult::Hints(sess) => {
            let hl = if let Some(ref mut js) = state.jump {
                js.hints = Some(sess);
                Some((js.dest, js.query.clone()))
            } else {
                None
            };
            if let Some((dest, q)) = hl {
                update_jump_highlights(dest, state, chrome, &q);
            }
            state.ui_dirty = true;
        }
        hints::JumpMatchResult::TooMany => {
            let hl = if let Some(ref mut js) = state.jump {
                js.hints = None;
                Some((js.dest, js.query.clone()))
            } else {
                None
            };
            if let Some((dest, q)) = hl {
                update_jump_highlights(dest, state, chrome, &q);
            }
            state.ui_dirty = true;
        }
    }
}

pub(super) fn update_link_jump_highlights(
    state: &AppState,
    chrome: &mut ChromeClient,
    filter: &str,
) {
    if let Some(sid) = state.tabs.active_session_id() {
        let expr = hints::link_jump_highlight_js(filter);
        let _ = chrome.send("Runtime.evaluate", json!({ "expression": expr }), Some(sid));
    }
}

pub(super) fn clear_link_jump_highlights(state: &AppState, chrome: &mut ChromeClient) {
    if let Some(sid) = state.tabs.active_session_id() {
        let _ = chrome.send(
            "Runtime.evaluate",
            json!({ "expression": hints::LINK_JUMP_CLEAR_HIGHLIGHT_JS }),
            Some(sid),
        );
    }
}

fn update_text_jump_highlights(state: &AppState, chrome: &mut ChromeClient, filter: &str) {
    if let Some(sid) = state.tabs.active_session_id() {
        let expr = hints::text_jump_highlight_js(filter);
        let _ = chrome.send("Runtime.evaluate", json!({ "expression": expr }), Some(sid));
    }
}

fn clear_text_jump_highlights(state: &AppState, chrome: &mut ChromeClient) {
    if let Some(sid) = state.tabs.active_session_id() {
        let _ = chrome.send(
            "Runtime.evaluate",
            json!({ "expression": hints::TEXT_JUMP_CLEAR_HIGHLIGHT_JS }),
            Some(sid),
        );
    }
}

fn update_jump_highlights(
    dest: JumpDest,
    state: &AppState,
    chrome: &mut ChromeClient,
    filter: &str,
) {
    match dest {
        JumpDest::Link { .. } => update_link_jump_highlights(state, chrome, filter),
        JumpDest::Pointer | JumpDest::Caret { .. } => {
            update_text_jump_highlights(state, chrome, filter);
        }
    }
}

fn clear_jump_highlights(dest: JumpDest, state: &AppState, chrome: &mut ChromeClient) {
    match dest {
        JumpDest::Link { .. } => clear_link_jump_highlights(state, chrome),
        JumpDest::Pointer | JumpDest::Caret { .. } => clear_text_jump_highlights(state, chrome),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn complete_text_jump(
    state: &mut AppState,
    dest: JumpDest,
    target: &hints::HintTarget,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    extra_out: &mut Vec<u8>,
) {
    clear_jump_highlights(dest, state, chrome);
    let (x, y) = (target.x, target.y);
    state.cursor.x = x;
    state.cursor.y = y;
    match dest {
        JumpDest::Link { new_tab } => {
            state.mode = Mode::Normal;
            if new_tab {
                if !target.href.is_empty() {
                    let _ = chrome.send("Target.createTarget", json!({ "url": target.href }), None);
                } else if let Some(sid) = state.tabs.active_session_id() {
                    click_at(chrome, sid, x, y, "middle");
                }
            } else if let Some(sid) = state.tabs.active_session_id() {
                click_at(chrome, sid, x, y, "left");
            }
        }
        JumpDest::Pointer => {
            state.mode = Mode::Pointer;
            state.cursor.clear_selection();
            state.caret_selection = SelectionMode::None;
            let (cw, ch) = term_size.cell_px();
            state.cursor.encode_show(
                cw,
                ch,
                state.row_offset(),
                effective_scale(scale, state.zoom_pct),
                extra_out,
            );
        }
        JumpDest::Caret {
            selection,
            extend_selection,
        } => {
            state.mode = Mode::Caret;
            state.cursor.clear_selection();
            state.keymap.clear();
            state.caret_selection = selection;
            if extend_selection {
                extend_caret_to(state, chrome, x, y, selection == SelectionMode::Line);
            } else {
                snap_caret_at(state, chrome, x, y, selection == SelectionMode::Line);
            }
        }
    }
    state.ui_dirty = true;
}

const JS_EXPAND_VLINE_HELPER: &str = "\
const expandVLine = (s, anchor, focus) => { \
    const mk = (p) => { const r = document.createRange(); r.setStart(p.node, p.offset); r.collapse(true); return r; }; \
    const ra = mk(anchor), rf = mk(focus); \
    const forward = ra.compareBoundaryPoints(Range.START_TO_START, rf) <= 0; \
    const first = forward ? anchor : focus; \
    const second = forward ? focus : anchor; \
    s.removeAllRanges(); s.addRange(mk(first)); \
    s.modify('move', 'backward', 'lineboundary'); \
    const lineStart = { node: s.focusNode, offset: s.focusOffset }; \
    s.removeAllRanges(); s.addRange(mk(second)); \
    s.modify('move', 'forward', 'lineboundary'); \
    const lineEnd = { node: s.focusNode, offset: s.focusOffset }; \
    if (forward) s.setBaseAndExtent(lineStart.node, lineStart.offset, lineEnd.node, lineEnd.offset); \
    else s.setBaseAndExtent(lineEnd.node, lineEnd.offset, lineStart.node, lineStart.offset); \
};";

pub(super) fn extend_caret_to(
    state: &mut AppState,
    chrome: &mut ChromeClient,
    x: i32,
    y: i32,
    line_mode: bool,
) {
    let Some(sid) = state.tabs.active_session_id().map(str::to_string) else {
        return;
    };
    let expr = if line_mode {
        format!(
            "(() => {{ \
                {JS_EXPAND_VLINE_HELPER} \
                let r = null; \
                if (document.caretRangeFromPoint) r = document.caretRangeFromPoint({x}, {y}); \
                else if (document.caretPositionFromPoint) {{ \
                    const p = document.caretPositionFromPoint({x}, {y}); \
                    if (p) {{ r = document.createRange(); r.setStart(p.offsetNode, p.offset); r.collapse(true); }} \
                }} \
                const sel = window.getSelection(); \
                if (!r || !sel) return ''; \
                const focus = {{ node: r.startContainer, offset: r.startOffset }}; \
                const anchor = window.__chrominal_vline_anchor || (sel.rangeCount > 0 ? {{ node: sel.anchorNode, offset: sel.anchorOffset }} : focus); \
                window.__chrominal_vline_anchor = anchor; \
                window.__chrominal_vline_focus = focus; \
                try {{ expandVLine(sel, anchor, focus); }} catch (_) {{}} \
                const b = r.getBoundingClientRect(); \
                return JSON.stringify({{ x: Math.round(b.left || {x}), y: Math.round(b.top || {y}), h: Math.round(b.height || 18) }}); \
            }})()"
        )
    } else {
        format!(
            "(() => {{ \
                let r = null; \
                if (document.caretRangeFromPoint) r = document.caretRangeFromPoint({x}, {y}); \
                else if (document.caretPositionFromPoint) {{ \
                    const p = document.caretPositionFromPoint({x}, {y}); \
                    if (p) {{ r = document.createRange(); r.setStart(p.offsetNode, p.offset); r.collapse(true); }} \
                }} \
                const sel = window.getSelection(); \
                if (!r || !sel) return ''; \
                if (sel.rangeCount > 0 && sel.extend) sel.extend(r.startContainer, r.startOffset); \
                else {{ sel.removeAllRanges(); sel.addRange(r); }} \
                const b = r.getBoundingClientRect(); \
                return JSON.stringify({{ x: Math.round(b.left || {x}), y: Math.round(b.top || {y}), h: Math.round(b.height || 18) }}); \
            }})()"
        )
    };
    if let Ok(eid) = chrome.send(
        "Runtime.evaluate",
        json!({ "expression": expr, "returnByValue": true }),
        Some(&sid),
    ) {
        state.pending_evals.insert(eid, EvalKind::CaretRect);
    }
}

pub(super) fn snap_caret_to_active_selection(state: &mut AppState, chrome: &mut ChromeClient) {
    let Some(sid) = state.tabs.active_session_id().map(str::to_string) else {
        return;
    };
    let expr = "(() => { \
        const sel = window.getSelection(); \
        if (!sel || sel.rangeCount === 0) return ''; \
        const r = sel.getRangeAt(0).cloneRange(); \
        r.collapse(true); \
        sel.removeAllRanges(); sel.addRange(r); \
        let b = r.getBoundingClientRect(); \
        if ((!b || (b.width === 0 && b.height === 0)) && r.getClientRects().length > 0) b = r.getClientRects()[0]; \
        return b ? JSON.stringify({ x: Math.round(b.left), y: Math.round(b.top), h: Math.round(b.height || 18) }) : ''; \
    })()";
    if let Ok(eid) = chrome.send(
        "Runtime.evaluate",
        json!({ "expression": expr, "returnByValue": true }),
        Some(&sid),
    ) {
        state.pending_evals.insert(eid, EvalKind::CaretRect);
    }
}

pub(super) fn handle_hints_key(
    state: &mut AppState,
    key: &KeyEvent,
    chrome: &mut ChromeClient,
    extra_out: &mut Vec<u8>,
) {
    state.ui_dirty = true;
    match key.code {
        KeyCode::Esc => {
            state.hints = None;
            state.mode = Mode::Normal;
        }
        KeyCode::Backspace => {
            if let Some(ref mut hs) = state.hints {
                hs.backspace();
            }
        }
        KeyCode::Char(ch) if !key.mods.ctrl && !key.mods.alt => {
            let activated = state
                .hints
                .as_mut()
                .and_then(|hs| hs.push_char(ch).map(|t| (t, hs.new_tab, hs.yank)));
            if let Some((target, new_tab, yank)) = activated {
                state.hints = None;
                state.mode = if target.editable && !yank && !new_tab {
                    Mode::Insert
                } else {
                    Mode::Normal
                };
                if yank {
                    if !target.href.is_empty() {
                        emit_osc52(extra_out, &target.href);
                        state.last_yank = Some(target.href);
                        state.set_notice("Copied link URL");
                    } else {
                        state.set_notice("Element has no href");
                    }
                } else if new_tab && !target.href.is_empty() {
                    let _ = chrome.send("Target.createTarget", json!({ "url": target.href }), None);
                } else if let Some(sid) = state.tabs.active_session_id() {
                    let button = if new_tab { "middle" } else { "left" };
                    click_at(chrome, sid, target.x, target.y, button);
                }
            }
        }
        _ => {}
    }
}

pub(super) fn handle_pointer_key(
    state: &mut AppState,
    key: &KeyEvent,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    extra_out: &mut Vec<u8>,
) {
    state.ui_dirty = true;
    let (cw, ch) = term_size.cell_px();
    let eff_scale = effective_scale(scale, state.zoom_pct);
    let max_x = ((term_size.width_px as f64) / eff_scale).round() as i32;
    let max_y = (((state.viewport_rows(term_size.rows) as u32 * ch as u32) as f64) / eff_scale)
        .round() as i32;
    let step_x = ((cw as f64) / eff_scale).round().max(4.0) as i32;
    let step_y = ((ch as f64) / eff_scale).round().max(4.0) as i32;
    let sid = state.tabs.active_session_id().map(str::to_string);

    let ctx = state.context();
    let Some(cmd) = state.keymap.handle_key(key, &ctx) else {
        return;
    };
    let mut moved = false;
    match cmd.command {
        CommandId::ExitMode => {
            if state.cursor.is_selecting() {
                state.cursor.clear_selection();
                if let Some(ref s) = sid {
                    clear_browser_selection(chrome, s);
                }
                return;
            }
            state.keymap.clear();
            state.cursor.encode_hide(extra_out);
            state.mode = Mode::Normal;
            return;
        }
        CommandId::OpenCommandPicker => {
            state.keymap.clear();
            super::commands::open_command_picker(state);
            return;
        }
        CommandId::ModeJump => {
            state.keymap.clear();
            state.jump = Some(JumpSession::new(JumpDest::Pointer, Mode::Pointer));
            state.mode = Mode::Jump;
            return;
        }
        CommandId::PointerMove => {
            let n = cmd.count.max(1) as i32;
            match cmd.args.as_str() {
                "left" => state.cursor.move_by(-step_x * n, 0, max_x, max_y),
                "right" => state.cursor.move_by(step_x * n, 0, max_x, max_y),
                "up" => state.cursor.move_by(0, -step_y * n, max_x, max_y),
                "down" => state.cursor.move_by(0, step_y * n, max_x, max_y),
                _ => return,
            }
            moved = true;
        }
        CommandId::PointerMoveCoarse => {
            let coarse = state.config.navigation.pointer_coarse_cells * cmd.count.max(1) as i32;
            match cmd.args.as_str() {
                "left" => state.cursor.move_by(-step_x * coarse, 0, max_x, max_y),
                "right" => state.cursor.move_by(step_x * coarse, 0, max_x, max_y),
                "up" => state.cursor.move_by(0, -step_y * coarse, max_x, max_y),
                "down" => state.cursor.move_by(0, step_y * coarse, max_x, max_y),
                _ => return,
            }
            moved = true;
        }
        CommandId::PointerMoveFine => {
            let fine = state.config.navigation.pointer_fine_px * cmd.count.max(1) as i32;
            match cmd.args.as_str() {
                "left" => state.cursor.move_by(-fine, 0, max_x, max_y),
                "right" => state.cursor.move_by(fine, 0, max_x, max_y),
                "up" => state.cursor.move_by(0, -fine, max_x, max_y),
                "down" => state.cursor.move_by(0, fine, max_x, max_y),
                _ => return,
            }
            moved = true;
        }
        CommandId::PointerClick => {
            state.cursor.clear_selection();
            match cmd.args.as_str() {
                "new-tab" | "middle" => {
                    if let Some(ref s) = sid {
                        open_link_new_tab_at(
                            state,
                            chrome,
                            s,
                            state.cursor.x,
                            state.cursor.y,
                            false,
                        );
                    }
                    if state.after_click == ClickBehavior::Normal {
                        state.keymap.clear();
                        state.cursor.encode_hide(extra_out);
                        state.mode = Mode::Normal;
                        return;
                    }
                }
                "right" => {
                    if let Some(ref s) = sid {
                        click_at(chrome, s, state.cursor.x, state.cursor.y, "right");
                    }
                }
                _ => {
                    if let Some(ref s) = sid {
                        click_at(chrome, s, state.cursor.x, state.cursor.y, "left");
                    }
                    if state.after_click == ClickBehavior::Normal {
                        state.keymap.clear();
                        state.cursor.encode_hide(extra_out);
                        state.mode = Mode::Normal;
                        return;
                    }
                }
            }
        }
        CommandId::SwitchToCaret => {
            state.cursor.clear_selection();
            state.mode = Mode::Caret;
            state.caret_selection = SelectionMode::None;
            state.keymap.clear();
            snap_caret_at(state, chrome, state.cursor.x, state.cursor.y, false);
            return;
        }
        CommandId::InsertClick => {
            state.cursor.clear_selection();
            if let Some(ref s) = sid {
                click_at(chrome, s, state.cursor.x, state.cursor.y, "left");
                if let Ok(eid) = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": CHECK_ACTIVE_EDITABLE_JS, "returnByValue": true }),
                    Some(s),
                ) {
                    state.pending_evals.insert(eid, EvalKind::CheckInsert);
                }
            }
            return;
        }
        CommandId::ToggleVisual => {
            toggle_pointer_selection(state, chrome, sid.as_deref(), SelectionMode::Char);
        }
        CommandId::ToggleVisualLine => {
            toggle_pointer_selection(state, chrome, sid.as_deref(), SelectionMode::Line);
        }
        CommandId::Yank => {
            let was_selecting = state.cursor.is_selecting();
            state.cursor.clear_selection();
            if let Some(ref s) = sid {
                let clear_js = if was_selecting {
                    "const s = window.getSelection(); if (s) s.removeAllRanges();"
                } else {
                    ""
                };
                let expr = format!(
                    "(() => {{ const sel = String(window.getSelection() || ''); {clear_js} if (sel) return sel; const el = document.elementFromPoint({}, {}); return el ? (el.href || el.innerText || '') : ''; }})()",
                    state.cursor.x, state.cursor.y
                );
                if let Ok(eid) = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": expr, "returnByValue": true }),
                    Some(s),
                ) {
                    state.pending_evals.insert(eid, EvalKind::YankUnderCursor);
                }
            }
        }
        CommandId::PointerSnap => {
            if let Some(ref s) = sid {
                let expr = format!(
                    "(() => {{ const els = document.querySelectorAll('a[href],button,input,select,textarea,[role=button]'); let best = null, bd = 1e9; for (const e of els) {{ const r = e.getBoundingClientRect(); if (r.width < 2 || r.height < 2) continue; const cx = r.left + r.width/2, cy = r.top + r.height/2; const d = Math.hypot(cx - {}, cy - {}); if (d > 4 && d < bd) {{ bd = d; best = {{ x: Math.round(cx), y: Math.round(cy) }}; }} }} return best ? JSON.stringify(best) : ''; }})()",
                    state.cursor.x, state.cursor.y
                );
                if let Ok(eid) = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": expr, "returnByValue": true }),
                    Some(s),
                ) {
                    state.pending_evals.insert(eid, EvalKind::SnapCursor);
                }
            }
        }
        _ => {}
    }

    if moved {
        state
            .cursor
            .encode_place(cw, ch, state.row_offset(), eff_scale, extra_out);
        if let Some((ax, ay)) = state.cursor.anchor {
            if let Some(ref s) = sid {
                update_pointer_selection(
                    chrome,
                    s,
                    ax,
                    ay,
                    state.cursor.x,
                    state.cursor.y,
                    state.cursor.selection_mode == SelectionMode::Line,
                );
            }
        } else if state.cursor.should_send_hover() {
            if let Some(ref s) = sid {
                let _ = chrome.send(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseMoved",
                        "x": state.cursor.x,
                        "y": state.cursor.y,
                        "buttons": 0,
                    }),
                    Some(s),
                );
            }
        }
    }
}

fn toggle_pointer_selection(
    state: &mut AppState,
    chrome: &mut ChromeClient,
    sid: Option<&str>,
    target: SelectionMode,
) {
    if state.cursor.selection_mode == target {
        state.cursor.clear_selection();
        if let Some(s) = sid {
            clear_browser_selection(chrome, s);
        }
        return;
    }
    let (ax, ay) = state
        .cursor
        .anchor
        .unwrap_or((state.cursor.x, state.cursor.y));
    state.cursor.anchor = Some((ax, ay));
    state.cursor.selection_mode = target;
    if let Some(s) = sid {
        update_pointer_selection(
            chrome,
            s,
            ax,
            ay,
            state.cursor.x,
            state.cursor.y,
            target == SelectionMode::Line,
        );
    }
}

pub(super) fn clear_browser_selection(chrome: &mut ChromeClient, sid: &str) {
    let _ = chrome.send(
        "Runtime.evaluate",
        json!({ "expression": "(() => { const s = window.getSelection(); if (s) s.removeAllRanges(); window.__chrominal_vline_anchor = null; window.__chrominal_vline_focus = null; })()" }),
        Some(sid),
    );
}

pub(super) fn update_pointer_selection(
    chrome: &mut ChromeClient,
    sid: &str,
    ax: i32,
    ay: i32,
    cx: i32,
    cy: i32,
    line_mode: bool,
) {
    let apply_js = if line_mode {
        format!(
            "{JS_EXPAND_VLINE_HELPER} \
            if (a && b) {{ const s = window.getSelection(); if (s) {{ try {{ expandVLine(s, a, b); }} catch (_) {{ s.setBaseAndExtent(a.node, a.offset, b.node, b.offset); }} }} }}"
        )
    } else {
        "if (a && b) { const s = window.getSelection(); if (s) s.setBaseAndExtent(a.node, a.offset, b.node, b.offset); }".to_string()
    };
    let expr = format!(
        "(() => {{ \
            const caretAt = (x, y) => {{ \
                if (document.caretRangeFromPoint) {{ const r = document.caretRangeFromPoint(x, y); return r ? {{ node: r.startContainer, offset: r.startOffset }} : null; }} \
                if (document.caretPositionFromPoint) {{ const p = document.caretPositionFromPoint(x, y); return p ? {{ node: p.offsetNode, offset: p.offset }} : null; }} \
                return null; \
            }}; \
            const a = caretAt({ax}, {ay}), b = caretAt({cx}, {cy}); \
            {apply_js} \
        }})()"
    );
    let _ = chrome.send("Runtime.evaluate", json!({ "expression": expr }), Some(sid));
}

pub(super) fn seed_cursor_from_mouse(state: &mut AppState, term_size: TermSize, scale: f64) {
    let (_, ch) = term_size.cell_px();
    let vp_height_px = (state.viewport_rows(term_size.rows) as u32) * (ch as u32);
    let (css_w, css_h) = zoomed_css_dims(term_size.width_px, vp_height_px, scale, state.zoom_pct);
    let (x, y) = state
        .last_mouse_css
        .unwrap_or(((css_w / 2) as i32, (css_h / 2) as i32));
    state.cursor.x = x.clamp(0, css_w.saturating_sub(1) as i32);
    state.cursor.y = y.clamp(0, css_h.saturating_sub(1) as i32);
}

pub(super) fn handle_caret_key(
    state: &mut AppState,
    key: &KeyEvent,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    extra_out: &mut Vec<u8>,
) {
    state.ui_dirty = true;
    let ctx = state.context();
    let Some(cmd) = state.keymap.handle_key(key, &ctx) else {
        return;
    };

    match cmd.command {
        CommandId::ExitMode => {
            if state.caret_selection.is_active() {
                state.caret_selection = SelectionMode::None;
                collapse_caret_selection(state, chrome);
                return;
            }
            state.keymap.clear();
            state.cursor.encode_hide(extra_out);
            state.mode = Mode::Normal;
        }
        CommandId::OpenCommandPicker => {
            state.keymap.clear();
            super::commands::open_command_picker(state);
        }
        CommandId::ModeJump => {
            state.keymap.clear();
            state.jump = Some(JumpSession::new(
                JumpDest::Caret {
                    selection: state.caret_selection,
                    extend_selection: state.caret_selection.is_active(),
                },
                Mode::Caret,
            ));
            state.mode = Mode::Jump;
        }
        CommandId::SwitchToPointer => {
            state.keymap.clear();
            state.caret_selection = SelectionMode::None;
            state.cursor.clear_selection();
            state.mode = Mode::Pointer;
            let (cw, ch) = term_size.cell_px();
            state.cursor.encode_show(
                cw,
                ch,
                state.row_offset(),
                effective_scale(scale, state.zoom_pct),
                extra_out,
            );
        }
        CommandId::ToggleVisual => {
            if state.caret_selection == SelectionMode::Char {
                state.caret_selection = SelectionMode::None;
                collapse_caret_selection(state, chrome);
            } else {
                state.caret_selection = SelectionMode::Char;
            }
        }
        CommandId::ToggleVisualLine => {
            if state.caret_selection == SelectionMode::Line {
                state.caret_selection = SelectionMode::None;
                collapse_caret_selection(state, chrome);
            } else {
                state.caret_selection = SelectionMode::Line;
                enter_caret_vline(state, chrome);
            }
        }
        CommandId::CaretActivate => {
            let new_tab = cmd.args == "new-tab";
            state.caret_selection = SelectionMode::None;
            let (cx, cy) = (state.cursor.x + 2, state.cursor.y + state.caret_height / 2);
            if let Some(sid) = state.tabs.active_session_id().map(str::to_string) {
                if new_tab {
                    open_link_new_tab_at(state, chrome, &sid, cx, cy, true);
                } else {
                    click_at(chrome, &sid, cx, cy, "left");
                }
            }
            if state.after_click == ClickBehavior::Normal {
                state.keymap.clear();
                state.cursor.encode_hide(extra_out);
                state.mode = Mode::Normal;
            }
        }
        CommandId::CaretRightClick => {
            state.caret_selection = SelectionMode::None;
            let (cx, cy) = (state.cursor.x + 2, state.cursor.y + state.caret_height / 2);
            if let Some(sid) = state.tabs.active_session_id() {
                click_at(chrome, sid, cx, cy, "right");
            }
        }
        CommandId::InsertClick => {
            state.caret_selection = SelectionMode::None;
            let (cx, cy) = (state.cursor.x + 2, state.cursor.y + state.caret_height / 2);
            if let Some(sid) = state.tabs.active_session_id().map(str::to_string) {
                click_at(chrome, &sid, cx, cy, "left");
                if let Ok(eid) = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": CHECK_ACTIVE_EDITABLE_JS, "returnByValue": true }),
                    Some(&sid),
                ) {
                    state.pending_evals.insert(eid, EvalKind::CheckInsert);
                }
            }
        }
        CommandId::Yank => {
            let was_selecting = state.caret_selection.is_active();
            state.caret_selection = SelectionMode::None;
            if let Some(sid) = state.tabs.active_session_id().map(str::to_string) {
                let expr = if was_selecting {
                    "(() => { \
                        const s = window.getSelection(); \
                        const text = String(s || ''); \
                        if (s && s.focusNode) { \
                            const r = document.createRange(); \
                            try { r.setStart(s.focusNode, s.focusOffset); r.collapse(true); s.removeAllRanges(); s.addRange(r); } catch (_) { s.removeAllRanges(); } \
                        } \
                        window.__chrominal_vline_anchor = null; \
                        window.__chrominal_vline_focus = null; \
                        return text; \
                    })()"
                } else {
                    "(() => { \
                        const s = window.getSelection(); \
                        const text = String(s || ''); \
                        if (text) return text; \
                        const n = s && s.focusNode; \
                        const el = n ? (n.nodeType === 1 ? n : n.parentElement) : null; \
                        const a = el && el.closest ? el.closest('a[href]') : null; \
                        return a ? a.href : ''; \
                    })()"
                };
                if let Ok(eid) = chrome.send(
                    "Runtime.evaluate",
                    json!({
                        "expression": expr,
                        "returnByValue": true,
                    }),
                    Some(&sid),
                ) {
                    state.pending_evals.insert(eid, EvalKind::YankUnderCursor);
                }
            }
        }
        CommandId::CaretMove => {
            let Some((dir, unit, uses_count)) = parse_caret_motion(&cmd.args) else {
                return;
            };
            let count = if uses_count { cmd.count.max(1) } else { 1 };
            let dir_str = match dir {
                CaretDir::Forward => "forward",
                CaretDir::Backward => "backward",
            };
            let unit_str = match unit {
                CaretUnit::Character => "character",
                CaretUnit::Word => "word",
                CaretUnit::Line => "line",
                CaretUnit::LineBoundary => "lineboundary",
                CaretUnit::ParagraphBoundary => "paragraphboundary",
            };
            match state.caret_selection {
                SelectionMode::Line => move_caret_vline(state, chrome, dir_str, unit_str, count),
                SelectionMode::Char => {
                    move_caret(state, chrome, "extend", dir_str, unit_str, count);
                }
                SelectionMode::None => {
                    move_caret(state, chrome, "move", dir_str, unit_str, count);
                }
            }
        }
        _ => {}
    }
}

fn collapse_caret_selection(state: &mut AppState, chrome: &mut ChromeClient) {
    let Some(sid) = state.tabs.active_session_id().map(str::to_string) else {
        return;
    };
    let expr = "(() => { \
        const s = window.getSelection(); \
        window.__chrominal_vline_anchor = null; \
        window.__chrominal_vline_focus = null; \
        if (!s || !s.focusNode) return ''; \
        const r = document.createRange(); \
        try { r.setStart(s.focusNode, s.focusOffset); r.collapse(true); s.removeAllRanges(); s.addRange(r); } catch (_) { return ''; } \
        let b = r.getBoundingClientRect(); \
        if ((!b || (b.width === 0 && b.height === 0)) && r.getClientRects().length > 0) b = r.getClientRects()[0]; \
        return b ? JSON.stringify({ x: Math.round(b.left), y: Math.round(b.top), h: Math.round(b.height || 18) }) : ''; \
    })()";
    if let Ok(eid) = chrome.send(
        "Runtime.evaluate",
        json!({ "expression": expr, "returnByValue": true }),
        Some(&sid),
    ) {
        state.pending_evals.insert(eid, EvalKind::CaretRect);
    }
}

fn enter_caret_vline(state: &mut AppState, chrome: &mut ChromeClient) {
    let Some(sid) = state.tabs.active_session_id().map(str::to_string) else {
        return;
    };
    let expr = format!(
        "(() => {{ \
            {JS_EXPAND_VLINE_HELPER} \
            const s = window.getSelection(); \
            if (!s || s.rangeCount === 0 || !s.focusNode) return ''; \
            const anchor = {{ node: s.anchorNode, offset: s.anchorOffset }}; \
            const focus = {{ node: s.focusNode, offset: s.focusOffset }}; \
            window.__chrominal_vline_anchor = anchor; \
            window.__chrominal_vline_focus = focus; \
            try {{ expandVLine(s, anchor, focus); }} catch (_) {{}} \
            const r = document.createRange(); \
            try {{ r.setStart(focus.node, focus.offset); r.collapse(true); }} catch (_) {{ return ''; }} \
            let b = r.getBoundingClientRect(); \
            if ((!b || (b.width === 0 && b.height === 0)) && r.getClientRects().length > 0) b = r.getClientRects()[0]; \
            return b ? JSON.stringify({{ x: Math.round(b.left), y: Math.round(b.top), h: Math.round(b.height || 18) }}) : ''; \
        }})()"
    );
    if let Ok(eid) = chrome.send(
        "Runtime.evaluate",
        json!({ "expression": expr, "returnByValue": true }),
        Some(&sid),
    ) {
        state.pending_evals.insert(eid, EvalKind::CaretRect);
    }
}

fn move_caret_vline(
    state: &mut AppState,
    chrome: &mut ChromeClient,
    direction: &str,
    granularity: &str,
    count: u32,
) {
    let Some(sid) = state.tabs.active_session_id().map(str::to_string) else {
        return;
    };
    let expr = format!(
        "(() => {{ \
            {JS_EXPAND_VLINE_HELPER} \
            const s = window.getSelection(); \
            if (!s || s.rangeCount === 0) return ''; \
            const anchor = window.__chrominal_vline_anchor || {{ node: s.anchorNode, offset: s.anchorOffset }}; \
            const focus = window.__chrominal_vline_focus || {{ node: s.focusNode, offset: s.focusOffset }}; \
            const fr = document.createRange(); \
            try {{ fr.setStart(focus.node, focus.offset); fr.collapse(true); }} catch (_) {{ return ''; }} \
            s.removeAllRanges(); s.addRange(fr); \
            for (let i = 0; i < {count}; i++) s.modify('move', '{direction}', '{granularity}'); \
            const newFocus = {{ node: s.focusNode, offset: s.focusOffset }}; \
            window.__chrominal_vline_anchor = anchor; \
            window.__chrominal_vline_focus = newFocus; \
            try {{ expandVLine(s, anchor, newFocus); }} catch (_) {{}} \
            const focusRect = () => {{ \
                if (!newFocus.node) return null; \
                const r = document.createRange(); \
                try {{ r.setStart(newFocus.node, newFocus.offset); r.collapse(true); }} catch (_) {{ return null; }} \
                let b = r.getBoundingClientRect(); \
                if ((!b || (b.width === 0 && b.height === 0)) && r.getClientRects().length > 0) b = r.getClientRects()[0]; \
                if (!b || (b.width === 0 && b.height === 0)) {{ \
                    const p = newFocus.node.nodeType === 1 ? newFocus.node : newFocus.node.parentElement; \
                    if (p) b = p.getBoundingClientRect(); \
                }} \
                return b; \
            }}; \
            let b = focusRect(); \
            if (b && (b.top < 0 || b.bottom > window.innerHeight)) {{ \
                const p = newFocus.node && (newFocus.node.nodeType === 1 ? newFocus.node : newFocus.node.parentElement); \
                if (p && p.scrollIntoView) p.scrollIntoView({{ block: 'nearest' }}); \
                b = focusRect(); \
            }} \
            return b ? JSON.stringify({{ x: Math.round(b.left), y: Math.round(b.top), h: Math.round(b.height || 18) }}) : ''; \
        }})()"
    );
    if let Ok(eid) = chrome.send(
        "Runtime.evaluate",
        json!({ "expression": expr, "returnByValue": true }),
        Some(&sid),
    ) {
        state.pending_evals.insert(eid, EvalKind::CaretRect);
    }
}

pub(super) fn snap_caret_at(
    state: &mut AppState,
    chrome: &mut ChromeClient,
    x: i32,
    y: i32,
    line_mode: bool,
) {
    let Some(sid) = state.tabs.active_session_id().map(str::to_string) else {
        return;
    };
    let vline_js = if line_mode {
        format!(
            "{JS_EXPAND_VLINE_HELPER} \
            if (s && s.focusNode) {{ \
                const pt = {{ node: s.focusNode, offset: s.focusOffset }}; \
                window.__chrominal_vline_anchor = pt; \
                window.__chrominal_vline_focus = pt; \
                try {{ expandVLine(s, pt, pt); }} catch (_) {{}} \
            }}"
        )
    } else {
        "window.__chrominal_vline_anchor = null; window.__chrominal_vline_focus = null;".to_string()
    };
    let expr = format!(
        "(() => {{ \
            const rectOf = (r) => {{ \
                let b = r.getBoundingClientRect(); \
                if ((!b || (b.width === 0 && b.height === 0)) && r.getClientRects().length > 0) b = r.getClientRects()[0]; \
                if (!b || (b.width === 0 && b.height === 0)) {{ \
                    const p = r.startContainer && r.startContainer.nodeType === 1 ? r.startContainer : r.startContainer && r.startContainer.parentElement; \
                    if (p) b = p.getBoundingClientRect(); \
                }} \
                return b ? {{ x: Math.round(b.left), y: Math.round(b.top), h: Math.round(b.height || 18) }} : null; \
            }}; \
            let r = null; \
            if (document.caretRangeFromPoint) r = document.caretRangeFromPoint({x}, {y}); \
            else if (document.caretPositionFromPoint) {{ \
                const p = document.caretPositionFromPoint({x}, {y}); \
                if (p) {{ r = document.createRange(); r.setStart(p.offsetNode, p.offset); r.collapse(true); }} \
            }} \
            const nearText = r && r.startContainer && r.startContainer.nodeType === 3 && (() => {{ \
                const b = rectOf(r); \
                return b && Math.hypot(b.x - {x}, b.y - {y}) <= 32; \
            }})(); \
            if (!nearText && document.body) {{ \
                const tw = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT); \
                let best = null, bd = 1e9, n; \
                while ((n = tw.nextNode())) {{ \
                    if (!n.nodeValue || !n.nodeValue.trim()) continue; \
                    const nr = document.createRange(); nr.selectNodeContents(n); \
                    const b = nr.getBoundingClientRect(); \
                    if (b.width < 1 || b.height < 1 || b.bottom < 0 || b.top > window.innerHeight) continue; \
                    const cx = Math.max(b.left, Math.min({x}, b.right)); \
                    const cy = Math.max(b.top, Math.min({y}, b.bottom)); \
                    const d = Math.hypot(cx - {x}, cy - {y}); \
                    if (d < bd) {{ bd = d; best = {{ node: n, end: {x} > (b.left + b.right) / 2 }}; }} \
                }} \
                if (best) {{ \
                    r = document.createRange(); \
                    r.setStart(best.node, best.end ? best.node.nodeValue.length : 0); \
                    r.collapse(true); \
                }} \
            }} \
            if (!r) return ''; \
            const b = rectOf(r); \
            const s = window.getSelection(); \
            if (s) {{ s.removeAllRanges(); s.addRange(r); }} \
            {vline_js} \
            return b ? JSON.stringify(b) : ''; \
        }})()"
    );
    if let Ok(eid) = chrome.send(
        "Runtime.evaluate",
        json!({ "expression": expr, "returnByValue": true }),
        Some(&sid),
    ) {
        state.pending_evals.insert(eid, EvalKind::CaretRect);
    }
}

pub(super) fn move_caret(
    state: &mut AppState,
    chrome: &mut ChromeClient,
    alter: &str,
    direction: &str,
    granularity: &str,
    count: u32,
) {
    let Some(sid) = state.tabs.active_session_id().map(str::to_string) else {
        return;
    };
    let expr = format!(
        "(() => {{ \
            const s = window.getSelection(); \
            if (!s || s.rangeCount === 0) return ''; \
            for (let i = 0; i < {count}; i++) s.modify('{alter}', '{direction}', '{granularity}'); \
            const focusRect = () => {{ \
                if (!s.focusNode) return null; \
                const r = document.createRange(); \
                try {{ r.setStart(s.focusNode, s.focusOffset); r.collapse(true); }} catch (_) {{ return null; }} \
                let b = r.getBoundingClientRect(); \
                if ((!b || (b.width === 0 && b.height === 0)) && r.getClientRects().length > 0) b = r.getClientRects()[0]; \
                if (!b || (b.width === 0 && b.height === 0)) {{ \
                    const p = s.focusNode.nodeType === 1 ? s.focusNode : s.focusNode.parentElement; \
                    if (p) b = p.getBoundingClientRect(); \
                }} \
                return b; \
            }}; \
            let b = focusRect(); \
            if (b && (b.top < 0 || b.bottom > window.innerHeight)) {{ \
                const p = s.focusNode && (s.focusNode.nodeType === 1 ? s.focusNode : s.focusNode.parentElement); \
                if (p && p.scrollIntoView) p.scrollIntoView({{ block: 'nearest' }}); \
                b = focusRect(); \
            }} \
            return b ? JSON.stringify({{ x: Math.round(b.left), y: Math.round(b.top), h: Math.round(b.height || 18) }}) : ''; \
        }})()"
    );
    if let Ok(eid) = chrome.send(
        "Runtime.evaluate",
        json!({ "expression": expr, "returnByValue": true }),
        Some(&sid),
    ) {
        state.pending_evals.insert(eid, EvalKind::CaretRect);
    }
}

fn open_link_new_tab_at(
    state: &mut AppState,
    chrome: &mut ChromeClient,
    sid: &str,
    x: i32,
    y: i32,
    prefer_caret: bool,
) {
    let expr = if prefer_caret {
        format!(
            "(() => {{ \
                const s = window.getSelection(); \
                const n = s && s.focusNode; \
                const f = n ? (n.nodeType === 1 ? n : n.parentElement) : null; \
                let a = f && f.closest ? f.closest('a[href]') : null; \
                if (!a) {{ \
                    const el = document.elementFromPoint({x}, {y}); \
                    a = el && el.closest ? el.closest('a[href]') : null; \
                }} \
                return a ? a.href : ''; \
            }})()"
        )
    } else {
        format!(
            "(() => {{ \
                const el = document.elementFromPoint({x}, {y}); \
                const a = el && el.closest ? el.closest('a[href]') : null; \
                return a ? a.href : ''; \
            }})()"
        )
    };
    if let Ok(eid) = chrome.send(
        "Runtime.evaluate",
        json!({ "expression": expr, "returnByValue": true }),
        Some(sid),
    ) {
        state.pending_evals.insert(
            eid,
            EvalKind::OpenLinkNewTab {
                fallback_pos: (x, y),
            },
        );
    }
}

pub(super) fn click_at(chrome: &mut ChromeClient, sid: &str, x: i32, y: i32, button: &str) {
    let buttons: u8 = match button {
        "right" => 2,
        "middle" => 4,
        _ => 1,
    };
    let _ = chrome.send(
        "Input.dispatchMouseEvent",
        json!({
            "type": "mousePressed",
            "x": x,
            "y": y,
            "button": button,
            "buttons": buttons,
            "clickCount": 1,
        }),
        Some(sid),
    );
    let _ = chrome.send(
        "Input.dispatchMouseEvent",
        json!({
            "type": "mouseReleased",
            "x": x,
            "y": y,
            "button": button,
            "buttons": 0,
            "clickCount": 1,
        }),
        Some(sid),
    );
}
