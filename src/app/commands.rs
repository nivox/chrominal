use std::time::{Duration, Instant};

use serde_json::json;

use super::modes::{
    seed_cursor_from_mouse, snap_caret_at, snap_caret_to_active_selection,
    update_link_jump_highlights,
};
use super::picker::handle_cookies_command;
use super::state::{AppState, EvalKind, JumpDest, JumpSession};
use super::ui::{
    emit_osc52, navigate_url, open_bookmark_picker, open_tab_picker, run_window_find,
    trigger_reader, CHECK_ACTIVE_EDITABLE_JS,
};
use super::viewport::{
    activate_current_tab_screencast, apply_zoom, effective_scale, reset_viewport_graphics,
    resize_viewport_zoomed, send_stuck_probe, step_zoom_in, switch_to_tab,
};
use crate::engine::host::ChromeClient;
use crate::engine::window::WindowTracker;
use crate::hints;
use crate::input::commands::{
    available_commands, AppContext, ArgSpec, CommandId, CommandSpec, ALL_COMMANDS,
};
use crate::input::keymap::{self, ShortcutInfo};
use crate::input::mode::{Mode, Overlay, PickerPayload, SelectionMode};
use crate::profile;
use crate::term::layers::Layers;
use crate::term::size::TermSize;
use crate::ui::dialog::DialogState;
use crate::ui::help::HelpState;
use crate::ui::picker::{PickerItem, PickerState};
use crate::ui::prompt::{PromptKind, PromptState};
use crate::ui::reader;

pub(super) fn format_command_preview(spec: &CommandSpec, shortcuts: &[ShortcutInfo]) -> String {
    let mut md = format!("# :{}", spec.name);
    if !spec.aliases.is_empty() {
        let aliases = spec
            .aliases
            .iter()
            .map(|a| format!(":{a}"))
            .collect::<Vec<_>>()
            .join(", ");
        md.push_str(&format!(" ({aliases})"));
    }
    md.push('\n');

    if !shortcuts.is_empty() {
        let formatted = shortcuts
            .iter()
            .map(|s| {
                if s.label.is_empty() {
                    format!("`{}`", s.keys)
                } else {
                    format!("`{}` ({})", s.keys, s.label)
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        md.push_str(&format!("\n**Shortcuts:** {formatted}\n"));
    }

    md.push_str(&format!("\n{}\n", spec.description));
    append_args_markdown(&mut md, spec.args);
    md
}

fn append_args_markdown(md: &mut String, args: &[ArgSpec]) {
    if args.is_empty() {
        return;
    }
    md.push_str("\n## Arguments\n\n");
    for arg in args {
        let req = if arg.required { "required" } else { "optional" };
        md.push_str(&format!(
            "- `{}` *({req})* — {}\n",
            arg.name, arg.description
        ));
        for choice in arg.choices {
            if choice.aliases.is_empty() {
                md.push_str(&format!(
                    "  - `{}` — {}\n",
                    choice.value, choice.description
                ));
            } else {
                let als = choice
                    .aliases
                    .iter()
                    .map(|a| format!("`{a}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                md.push_str(&format!(
                    "  - `{}` (alias {als}) — {}\n",
                    choice.value, choice.description
                ));
            }
        }
    }
}

pub(super) fn open_command_picker(state: &mut AppState) {
    let ctx = state.context();
    open_command_picker_with_ctx(state, ctx);
}

pub(super) fn open_command_picker_with_ctx(state: &mut AppState, ctx: AppContext) {
    let items: Vec<PickerItem<PickerPayload>> = available_commands(&ctx)
        .into_iter()
        .map(|spec| {
            let shortcuts = state.keymap.bindings_for(spec.id, &ctx);
            let right_badge = if shortcuts.is_empty() {
                None
            } else {
                Some(
                    shortcuts
                        .iter()
                        .map(|s| s.keys.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                )
            };
            PickerItem {
                id: PickerPayload::Command(spec.id),
                title: spec.name.to_string(),
                subtitle: spec.summary.to_string(),
                aliases: spec.aliases.iter().map(|s| (*s).to_string()).collect(),
                right_badge,
                active_marker: false,
                thumbnail: None,
                preview_text: Some(format_command_preview(spec, &shortcuts)),
            }
        })
        .collect();
    state.open_picker_new_tab = None;
    state.live_search_active = false;
    state.command_picker_ctx = Some(ctx);
    state.overlay = Overlay::Picker(
        PickerState::new("Commands (Tab: complete)", items)
            .with_compact_list()
            .with_markdown_preview()
            .with_first_token_filter(),
    );
    state.ui_dirty = true;
}

#[allow(clippy::too_many_arguments)]
pub(super) fn execute_command(
    state: &mut AppState,
    cmd: CommandId,
    arg: &str,
    count: u32,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    wt: &mut WindowTracker,
    layers: &mut Layers,
    extra_out: &mut Vec<u8>,
) {
    let sid = state.tabs.active_session_id().map(str::to_string);
    let arg = arg.trim();
    match cmd {
        CommandId::OpenCommandPicker => {
            open_command_picker(state);
        }
        CommandId::Quit => {
            state.quit = true;
        }
        CommandId::Open => {
            if arg.is_empty() {
                open_bookmark_picker(state, false);
            } else {
                send_stuck_probe(state, chrome);
                let url = keymap::normalize_url_with(arg, &state.config.browser.search_engine);
                navigate_url(chrome, sid.as_deref(), &url, false);
                if let Some(t) = state.tabs.active_mut() {
                    t.url = url;
                    t.loading = true;
                }
            }
        }
        CommandId::TabNew => {
            if arg == "--picker" {
                open_bookmark_picker(state, true);
            } else {
                let url = if arg.is_empty() {
                    state.new_tab_url.clone()
                } else {
                    keymap::normalize_url_with(arg, &state.config.browser.search_engine)
                };
                navigate_url(chrome, sid.as_deref(), &url, true);
            }
        }
        CommandId::TabClose => {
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
        CommandId::TabNext => {
            if state.tabs.len() > 1 {
                let next = (state.tabs.active_idx + 1) % state.tabs.len();
                switch_to_tab(state, next, chrome, term_size, scale, wt, layers, extra_out);
            }
        }
        CommandId::TabPrev => {
            if state.tabs.len() > 1 {
                let prev = if state.tabs.active_idx == 0 {
                    state.tabs.len() - 1
                } else {
                    state.tabs.active_idx - 1
                };
                switch_to_tab(state, prev, chrome, term_size, scale, wt, layers, extra_out);
            }
        }
        CommandId::TabLast => {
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
        CommandId::TabPicker => {
            if let Some((rgb, w, h)) = layers.prev_frame() {
                state.tabs.update_active_thumbnail(rgb, w, h);
            }
            open_tab_picker(state);
        }
        CommandId::Reload => {
            let bypass_cache = matches!(arg, "hard" | "bypass-cache");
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
        CommandId::HistoryBack => {
            send_stuck_probe(state, chrome);
            if let Some(ref s) = sid {
                let _ = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": "history.back()" }),
                    Some(s),
                );
            }
        }
        CommandId::HistoryForward => {
            send_stuck_probe(state, chrome);
            if let Some(ref s) = sid {
                let _ = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": "history.forward()" }),
                    Some(s),
                );
            }
        }
        CommandId::Scroll => {
            let step = state.config.navigation.scroll_step * count.max(1) as i32;
            match arg {
                "down" => state.pending_scroll.1 = state.pending_scroll.1.saturating_add(step),
                "up" => state.pending_scroll.1 = state.pending_scroll.1.saturating_sub(step),
                "right" => state.pending_scroll.0 = state.pending_scroll.0.saturating_add(step),
                "left" => state.pending_scroll.0 = state.pending_scroll.0.saturating_sub(step),
                _ => {}
            }
        }
        CommandId::ScrollHalfPage => {
            let factor = effective_scale(scale, state.zoom_pct);
            let half = ((term_size.height_px as f64 / factor) / 2.0)
                .round()
                .max(100.0) as i32;
            let dy = if arg == "up" { -half } else { half };
            state.pending_scroll.1 = state.pending_scroll.1.saturating_add(dy);
        }
        CommandId::ScrollTop => {
            if let Some(ref s) = sid {
                let expr = if state.reader_overlay_active {
                    "(() => { const r = document.getElementById('__chrominal_reader'); if (r) r.scrollTop = 0; else window.scrollTo(0, 0); })()"
                } else {
                    "window.scrollTo(0, 0)"
                };
                let _ = chrome.send("Runtime.evaluate", json!({ "expression": expr }), Some(s));
            }
        }
        CommandId::ScrollBottom => {
            if let Some(ref s) = sid {
                let expr = if state.reader_overlay_active {
                    "(() => { const r = document.getElementById('__chrominal_reader'); if (r) r.scrollTop = r.scrollHeight; else window.scrollTo(0, document.documentElement.scrollHeight); })()"
                } else {
                    "window.scrollTo(0, document.documentElement.scrollHeight)"
                };
                let _ = chrome.send("Runtime.evaluate", json!({ "expression": expr }), Some(s));
            }
        }
        CommandId::Find => {
            state.live_search_active = true;
            state.live_search_gen = state.live_search_gen.wrapping_add(1);
            state.open_picker_new_tab = None;
            let heading = if state.suspended_reader.is_some() {
                "Find in Reader"
            } else {
                "Find in Page"
            };
            state.overlay = Overlay::Picker(
                PickerState::new(heading, Vec::new())
                    .with_compact_list()
                    .with_preview_highlight(),
            );
            state.ui_dirty = true;
        }
        CommandId::FindBackward => {
            state.overlay = Overlay::Prompt(PromptState::new(PromptKind::FindBackward, ""));
            state.ui_dirty = true;
        }
        CommandId::FindNext | CommandId::FindPrev => {
            if !state.last_search.is_empty() {
                let q = state.last_search.clone();
                run_window_find(chrome, sid.as_deref(), &q, cmd == CommandId::FindPrev);
            }
        }
        CommandId::YankUrl => {
            let url = state.active_url().to_string();
            emit_osc52(extra_out, &url);
            state.last_yank = Some(url);
            state.set_notice("Copied URL");
        }
        CommandId::YankSelection => {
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
        CommandId::OpenClipboard => {
            let new_tab = arg == "new-tab";
            extra_out.extend_from_slice(b"\x1b]52;c;?\x1b\\");
            state.pending_clip_open = Some((new_tab, Instant::now() + Duration::from_millis(250)));
        }
        CommandId::EnterInsert => {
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
        CommandId::EnterBrowser => state.mode = Mode::Browser,
        CommandId::EnterPointer => {
            seed_cursor_from_mouse(state, term_size, scale);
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
            state.ui_dirty = true;
        }
        CommandId::JumpToPointer => {
            state.jump = Some(JumpSession::new(JumpDest::Pointer, Mode::Normal));
            state.mode = Mode::Jump;
            state.ui_dirty = true;
        }
        CommandId::EnterCaret => {
            seed_cursor_from_mouse(state, term_size, scale);
            state.mode = Mode::Caret;
            state.cursor.clear_selection();
            state.caret_selection = SelectionMode::None;
            state.keymap.clear();
            if state.has_selection {
                snap_caret_to_active_selection(state, chrome);
            } else {
                snap_caret_at(state, chrome, state.cursor.x, state.cursor.y, false);
            }
            state.ui_dirty = true;
        }
        CommandId::JumpToCaret => {
            state.jump = Some(JumpSession::new(
                JumpDest::Caret {
                    selection: SelectionMode::None,
                    extend_selection: false,
                },
                Mode::Normal,
            ));
            state.mode = Mode::Jump;
            state.ui_dirty = true;
        }
        CommandId::JumpToVisual => {
            state.jump = Some(JumpSession::new(
                JumpDest::Caret {
                    selection: SelectionMode::Char,
                    extend_selection: false,
                },
                Mode::Normal,
            ));
            state.mode = Mode::Jump;
            state.ui_dirty = true;
        }
        CommandId::JumpToVisualLine => {
            state.jump = Some(JumpSession::new(
                JumpDest::Caret {
                    selection: SelectionMode::Line,
                    extend_selection: false,
                },
                Mode::Normal,
            ));
            state.mode = Mode::Jump;
            state.ui_dirty = true;
        }
        CommandId::LinkJump => {
            let new_tab = arg == "new-tab";
            state.jump = Some(JumpSession::new(JumpDest::Link { new_tab }, Mode::Normal));
            state.mode = Mode::Jump;
            update_link_jump_highlights(state, chrome, "");
            state.ui_dirty = true;
        }
        CommandId::Hints => {
            let new_tab = arg == "new-tab";
            let yank = arg == "yank";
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
        CommandId::FocusInput => {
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
        CommandId::LinkPicker => {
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
        CommandId::OutlinePicker => {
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
        CommandId::JumpHeadingNext | CommandId::JumpHeadingPrev => {
            if let Some(ref s) = sid {
                let expr = hints::jump_heading_js(cmd == CommandId::JumpHeadingPrev);
                let _ = chrome.send("Runtime.evaluate", json!({ "expression": expr }), Some(s));
            }
        }
        CommandId::Reader => match arg {
            "" | "text" => {
                if state.reader_overlay_active && state.last_reader_article.is_some() {
                    if let Some(ref s) = sid {
                        if let Ok(eid) = chrome.send(
                            "Runtime.evaluate",
                            json!({
                                "expression": reader::reader_overlay_remove_js(true),
                                "returnByValue": true,
                            }),
                            Some(s),
                        ) {
                            state
                                .pending_evals
                                .insert(eid, EvalKind::ReaderSwitchToText);
                        }
                    }
                    state.reader_overlay_active = false;
                    state.ui_dirty = true;
                } else {
                    trigger_reader(state, chrome, true);
                }
            }
            "html" | "overlay" => {
                trigger_reader(state, chrome, false);
            }
            _ => state.set_notice("Usage: :reader [text|html]"),
        },
        CommandId::ExitReaderOverlay => {
            if state.reader_overlay_active {
                if let Some(ref s) = sid {
                    let _ = chrome.send(
                        "Runtime.evaluate",
                        json!({ "expression": reader::reader_overlay_remove_js(true) }),
                        Some(s),
                    );
                }
                state.reader_overlay_active = false;
                state.set_notice("Exited reader mode");
                state.ui_dirty = true;
            }
        }
        CommandId::Bookmark => {
            let title = state.active_title().to_string();
            let url = state.active_url().to_string();
            match profile::toggle_bookmark(&state.profile_dir, &title, &url) {
                Ok(true) => state.set_notice("Bookmarked"),
                Ok(false) => state.set_notice("Removed bookmark"),
                Err(e) => state.set_notice(e),
            }
        }
        CommandId::Cookies => {
            handle_cookies_command(state, chrome, arg);
        }
        CommandId::ToggleTopBar => {
            state.show_top_bar = !state.show_top_bar;
            resize_after_bar_toggle(
                state,
                sid.as_deref(),
                chrome,
                term_size,
                scale,
                wt,
                layers,
                extra_out,
            );
        }
        CommandId::TogglePerfBar => {
            state.show_perf_bar = !state.show_perf_bar;
            state.perf.invalidate_ui();
            resize_after_bar_toggle(
                state,
                sid.as_deref(),
                chrome,
                term_size,
                scale,
                wt,
                layers,
                extra_out,
            );
            state.ui_dirty = true;
        }
        CommandId::DarkMode => {
            let cur = state
                .tabs
                .active()
                .and_then(|t| t.dark_mode)
                .unwrap_or(state.config.display.dark_mode);
            let next = if arg.is_empty() {
                cur.next()
            } else {
                match crate::cli::parse_dark_mode(arg) {
                    Ok(m) => m,
                    Err(_) => {
                        state.set_notice("Usage: :dark [off|prefer|force]");
                        return;
                    }
                }
            };
            if let Some(ref s) = sid {
                if let Some(t) = state.tabs.active_mut() {
                    t.dark_mode = Some(next);
                }
                let _ = chrome.apply_dark_mode(s, next);
                state.set_notice(format!("Dark mode: {}", next.as_str()));
                state.ui_dirty = true;
            }
        }
        CommandId::OpenChrome => {
            state.overlay = Overlay::Dialog(DialogState::new(
                "chrome_launch".to_string(),
                "This will close chrominal and open a real Chrome window using this profile. Make sure no other chrominal instance is running.".to_string(),
                String::new(),
            ));
        }
        CommandId::ZoomIn => {
            apply_zoom(
                state,
                step_zoom_in(state.zoom_pct, 1, &state.config.display.zoom_levels),
                chrome,
                term_size,
                scale,
                wt,
                layers,
                extra_out,
            );
        }
        CommandId::ZoomOut => {
            apply_zoom(
                state,
                step_zoom_in(state.zoom_pct, -1, &state.config.display.zoom_levels),
                chrome,
                term_size,
                scale,
                wt,
                layers,
                extra_out,
            );
        }
        CommandId::ZoomReset => {
            apply_zoom(
                state,
                state.config.display.default_zoom,
                chrome,
                term_size,
                scale,
                wt,
                layers,
                extra_out,
            );
        }
        CommandId::Help => {
            open_help_overlay(state);
        }
        CommandId::Shortcuts => {
            open_shortcuts_picker(state);
        }
        _ => {}
    }
}

pub(super) fn open_help_overlay(state: &mut AppState) {
    state.open_picker_new_tab = None;
    state.live_search_active = false;
    state.command_picker_ctx = None;
    state.overlay = Overlay::Help(HelpState::new(&state.keymap));
    state.ui_dirty = true;
}

pub(super) fn format_shortcut_action_preview(
    spec: &CommandSpec,
    by_scope: &[(keymap::BindingScope, Vec<ShortcutInfo>)],
) -> String {
    let mut md = format!("# {}", spec.name);
    if !spec.aliases.is_empty() {
        let aliases = spec.aliases.join(", ");
        md.push_str(&format!(" ({aliases})"));
    }
    md.push('\n');

    let contexts = spec
        .scopes
        .iter()
        .map(|s| format!("`{}`", s.config_name()))
        .collect::<Vec<_>>()
        .join(", ");
    md.push_str(&format!("\n**Contexts:** {contexts}\n"));

    if !by_scope.is_empty() {
        md.push_str("\n**Shortcuts:**\n");
        for (scope, list) in by_scope {
            let formatted = list
                .iter()
                .map(|s| {
                    if s.label.is_empty() {
                        format!("`{}`", s.keys)
                    } else {
                        format!("`{}` ({})", s.keys, s.label)
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            md.push_str(&format!("- `{}`: {formatted}\n", scope.config_name()));
        }
    }

    md.push_str(&format!("\n{}\n", spec.description));
    append_args_markdown(&mut md, spec.args);
    md
}

pub(super) fn open_shortcuts_picker(state: &mut AppState) {
    let items: Vec<PickerItem<PickerPayload>> = ALL_COMMANDS
        .iter()
        .map(|spec| {
            let by_scope = state.keymap.all_bindings_by_scope(spec.id);
            let mut aliases: Vec<String> = spec.aliases.iter().map(|s| (*s).to_string()).collect();
            for s in spec.scopes {
                aliases.push(s.config_name().to_string());
            }
            let right_badge = Some(
                spec.scopes
                    .iter()
                    .map(|s| s.config_name())
                    .collect::<Vec<_>>()
                    .join(", "),
            );
            PickerItem {
                id: PickerPayload::ShortcutAction,
                title: spec.name.to_string(),
                subtitle: spec.summary.to_string(),
                aliases,
                right_badge,
                active_marker: false,
                thumbnail: None,
                preview_text: Some(format_shortcut_action_preview(spec, &by_scope)),
            }
        })
        .collect();
    state.open_picker_new_tab = None;
    state.live_search_active = false;
    state.command_picker_ctx = None;
    state.overlay = Overlay::Picker(
        PickerState::new("Shortcuts & Actions (all modes)", items)
            .with_compact_list()
            .with_markdown_preview(),
    );
    state.ui_dirty = true;
}

#[allow(clippy::too_many_arguments)]
fn resize_after_bar_toggle(
    state: &mut AppState,
    sid: Option<&str>,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    wt: &mut WindowTracker,
    layers: &mut Layers,
    extra_out: &mut Vec<u8>,
) {
    reset_viewport_graphics(state, layers, term_size, scale, extra_out);
    if let Some(s) = sid {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::commands::{command_spec, AppContext};
    use crate::input::keymap::Keymap;

    #[test]
    fn formats_command_preview_markdown_for_reader_and_cookies() {
        let km = Keymap::default();
        let ctx = AppContext::default();

        let reader = command_spec(CommandId::Reader);
        let reader_md = format_command_preview(reader, &km.bindings_for(CommandId::Reader, &ctx));
        assert!(reader_md.contains("# :reader"));
        assert!(reader_md.contains("**Shortcuts:** `gr` (text), `gR` (html)"));
        assert!(reader_md.contains("## Arguments"));
        assert!(reader_md.contains("`text`"));
        assert!(reader_md.contains("`html`"));

        let cookies = command_spec(CommandId::Cookies);
        let cookies_md = format_command_preview(cookies, &[]);
        assert!(cookies_md.contains("# :cookies"));
        assert!(cookies_md.contains("`clear`"));
        assert!(cookies_md.contains("`domain`"));
    }
}
