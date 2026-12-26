use std::time::Instant;

use serde::Deserialize;
use serde_json::{json, Value};

use super::modes::{apply_jump_recompute, click_at, update_pointer_selection};
use super::overlays::open_context_menu;
use super::picker::handle_cookies_response;
use super::state::{AppState, EvalKind, PendingEditor};
use super::ui::{emit_osc52, format_search_picker_item, SearchItemMeta};
use super::viewport::{
    activate_current_tab_screencast, attach_target, effective_scale, reset_viewport_graphics,
    resize_viewport_zoomed,
};
use crate::engine::host::ChromeClient;
use crate::engine::window::WindowTracker;
use crate::hints::{self, GridMetrics, HintSession};
use crate::input::commands::{AppContext, CommandId};
use crate::input::mode::{Mode, Overlay, PickerPayload, SelectionMode};
use crate::profile;
use crate::term::layers::Layers;
use crate::term::size::TermSize;
use crate::ui::dialog::DialogState;
use crate::ui::picker::{PickerItem, PickerState};
use crate::ui::reader::{self, ExtractedArticle, ReaderState};

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScreencastMetadata {
    #[serde(default)]
    scroll_offset_x: Option<f64>,
    #[serde(default)]
    scroll_offset_y: Option<f64>,
    #[serde(default)]
    device_width: Option<f64>,
    #[serde(default)]
    device_height: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct JavascriptDialogParams {
    #[serde(rename = "type", default = "default_dialog_type")]
    kind: String,
    #[serde(default)]
    message: String,
    #[serde(rename = "defaultPrompt", default)]
    default_prompt: String,
}

fn default_dialog_type() -> String {
    "alert".to_string()
}

#[derive(Debug, Deserialize)]
struct TargetInfo {
    #[serde(rename = "targetId")]
    target_id: String,
    #[serde(rename = "type", default)]
    target_type: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(rename = "openerId", default)]
    opener_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct BindingCalledParams {
    #[serde(default)]
    name: String,
    #[serde(default)]
    payload: String,
}

#[derive(Debug, Deserialize)]
struct PointPayload {
    x: i64,
    y: i64,
    #[serde(default)]
    h: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct EditorInputPayload {
    kind: String,
    value: String,
}

struct CdpCtx<'a> {
    state: &'a mut AppState,
    chrome: &'a mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    wt: &'a mut WindowTracker,
    layers: &'a mut Layers,
    newest_frame: &'a mut Option<(u64, String, String, Option<i32>)>,
    extra_out: &'a mut Vec<u8>,
}

impl CdpCtx<'_> {
    fn grid_metrics(&self) -> GridMetrics {
        let (cw, ch) = self.term_size.cell_px();
        GridMetrics {
            cell_w: cw,
            cell_h: ch,
            row_offset: self.state.row_offset(),
            cols: self.term_size.cols,
            rows: self.term_size.rows,
            scale: effective_scale(self.scale, self.state.zoom_pct),
            hint_scale: self.state.hint_scale,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_cdp_message(
    state: &mut AppState,
    msg: &mut Value,
    version_id: u64,
    get_targets_id: u64,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    wt: &mut WindowTracker,
    layers: &mut Layers,
    newest_frame: &mut Option<(u64, String, String, Option<i32>)>,
    extra_out: &mut Vec<u8>,
) -> Result<(), String> {
    let mut ctx = CdpCtx {
        state,
        chrome,
        term_size,
        scale,
        wt,
        layers,
        newest_frame,
        extra_out,
    };

    if let Some(id) = msg.get("id").and_then(Value::as_u64) {
        return handle_cdp_response(&mut ctx, id, version_id, get_targets_id, msg);
    }

    handle_cdp_event(&mut ctx, msg)
}

fn handle_cdp_response(
    ctx: &mut CdpCtx<'_>,
    id: u64,
    version_id: u64,
    get_targets_id: u64,
    msg: &Value,
) -> Result<(), String> {
    if let Some(rtt_ms) = ctx.chrome.take_rtt_ms(id) {
        ctx.state.screencast.on_cdp_rtt(rtt_ms);
    }
    if id == version_id {
        if let Some(ua) = msg.pointer("/result/userAgent").and_then(Value::as_str) {
            ctx.state.user_agent = Some(ua.to_string());
            if let Some(sid) = ctx.state.tabs.active_session_id() {
                let _ = ctx.chrome.apply_user_agent_override(sid, ua);
            }
        }
        return Ok(());
    }
    if id == get_targets_id {
        return handle_get_targets_response(ctx, msg);
    }
    if ctx.state.pending_window_req == Some(id) {
        ctx.state.pending_window_req = None;
        handle_window_for_target_response(ctx, msg);
        return Ok(());
    }
    if let Some(tid) = ctx.state.pending_attaches.remove(&id) {
        return handle_attach_response(ctx, &tid, msg);
    }
    if let Some(cookie_kind) = ctx.state.pending_cookies.remove(&id) {
        handle_cookies_response(ctx.state, ctx.chrome, cookie_kind, msg);
        return Ok(());
    }
    if let Some(kind) = ctx.state.pending_evals.remove(&id) {
        handle_eval_result(ctx, id, kind, msg);
    }
    Ok(())
}

fn handle_get_targets_response(ctx: &mut CdpCtx<'_>, msg: &Value) -> Result<(), String> {
    let Some(infos) = msg.pointer("/result/targetInfos").and_then(Value::as_array) else {
        return Ok(());
    };
    let mut found = false;
    for raw_info in infos {
        let Ok(info) = serde_json::from_value::<TargetInfo>(raw_info.clone()) else {
            continue;
        };
        if info.target_type != "page" {
            continue;
        }
        if ctx.state.tabs.find_by_target(&info.target_id).is_none() {
            let tid = info.target_id.clone();
            ctx.state
                .tabs
                .add_tab(info.target_id, info.url, info.title, None, !found);
            attach_target(ctx.state, ctx.chrome, &tid)?;
        }
        found = true;
    }
    if !found {
        ctx.chrome.send(
            "Target.createTarget",
            json!({ "url": ctx.state.start_page_url }),
            None,
        )?;
    }
    Ok(())
}

fn handle_window_for_target_response(ctx: &mut CdpCtx<'_>, msg: &Value) {
    let Some(wid) = msg.pointer("/result/windowId").and_then(Value::as_i64) else {
        return;
    };
    ctx.wt.window_id = Some(wid);
    let (win_w, win_h) = ctx.wt.desired_window_bounds(ctx.wt.requested_viewport);
    let _ = ctx.chrome.send(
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

fn handle_attach_response(ctx: &mut CdpCtx<'_>, tid: &str, msg: &Value) -> Result<(), String> {
    let Some(sid) = msg.pointer("/result/sessionId").and_then(Value::as_str) else {
        return Ok(());
    };
    ctx.state.tabs.set_session(tid, sid.to_string());
    ctx.chrome.send("Page.enable", json!({}), Some(sid))?;
    ctx.chrome.install_page_hooks(sid)?;
    if let Some(ref ua) = ctx.state.user_agent {
        let _ = ctx.chrome.apply_user_agent_override(sid, ua);
    }
    let dark_mode = ctx
        .state
        .tabs
        .find_by_target(tid)
        .and_then(|idx| ctx.state.tabs.tabs[idx].dark_mode)
        .unwrap_or(ctx.state.config.display.dark_mode);
    if dark_mode != crate::cli::DarkMode::Off {
        let _ = ctx.chrome.apply_dark_mode(sid, dark_mode);
    }
    let is_active = ctx.state.tabs.active().is_some_and(|t| t.target_id == tid);
    if is_active {
        if ctx.wt.window_id.is_none() && ctx.state.pending_window_req.is_none() {
            if let Ok(wid_req) = ctx.chrome.send(
                "Browser.getWindowForTarget",
                json!({ "targetId": tid }),
                None,
            ) {
                ctx.state.pending_window_req = Some(wid_req);
            }
        }
        let vp_rows = ctx.state.viewport_rows(ctx.term_size.rows);
        resize_viewport_zoomed(
            ctx.chrome,
            sid,
            ctx.term_size,
            vp_rows,
            ctx.scale,
            ctx.state.zoom_pct,
            &ctx.state.screencast,
            ctx.wt,
        )?;
        if !ctx.state.initial_navigated {
            ctx.state.initial_navigated = true;
            let url = ctx.state.initial_url.clone();
            if let Some(t) = ctx.state.tabs.active_mut() {
                t.url = url.clone();
            }
            ctx.chrome
                .send("Page.navigate", json!({ "url": url }), Some(sid))?;
        }
    }
    ctx.state.ui_dirty = true;
    Ok(())
}

fn handle_eval_result(ctx: &mut CdpCtx<'_>, id: u64, kind: EvalKind, msg: &Value) {
    let Some(val_str) = msg.pointer("/result/result/value").and_then(Value::as_str) else {
        if matches!(kind, EvalKind::StuckProbe)
            && ctx.state.stuck_probe.as_ref().map(|p| p.eval_id) == Some(id)
        {
            ctx.state.stuck_probe = None;
        }
        return;
    };
    match kind {
        EvalKind::Title => {
            if let Some(sid) = msg.get("sessionId").and_then(Value::as_str) {
                if let Some(idx) = ctx.state.tabs.find_by_session(sid) {
                    if !val_str.is_empty() && ctx.state.tabs.tabs[idx].title != val_str {
                        ctx.state.tabs.tabs[idx].title = val_str.to_string();
                        ctx.state.ui_dirty = true;
                    }
                }
            }
        }
        EvalKind::Hints { new_tab, yank } => {
            let grid = ctx.grid_metrics();
            let alphabet = ctx.state.config.hints_alphabet_chars();
            if let Some(sess) =
                HintSession::from_json_with_alphabet(val_str, new_tab, yank, grid, &alphabet)
            {
                ctx.state.hints = Some(sess);
                ctx.state.mode = Mode::Hints;
                ctx.state.ui_dirty = true;
            } else {
                ctx.state.set_notice("No clickable elements");
            }
        }
        EvalKind::FocusInput => handle_focus_input_eval(ctx, val_str),
        EvalKind::CheckInsert => handle_check_insert_eval(ctx, val_str),
        EvalKind::ReadInputForEditor => handle_read_input_for_editor(ctx.state, val_str),
        EvalKind::LinkPicker => open_link_picker(ctx.state, val_str),
        EvalKind::OutlinePicker => open_outline_picker(ctx.state, val_str),
        EvalKind::TextJump { gen } => handle_text_jump_eval(ctx, gen, val_str),
        EvalKind::LiveSearch { gen } => update_live_search_picker(ctx.state, gen, val_str),
        EvalKind::Reader { text_mode } => handle_reader_eval(ctx, text_mode, val_str),
        EvalKind::ReaderSwitchToText => {
            let pos = reader::ReaderScrollPos::from_json(val_str);
            if let Some(art) = ctx.state.last_reader_article.clone() {
                let max_w = ctx.state.config.reader.max_width;
                ctx.state.overlay =
                    Overlay::Reader(ReaderState::new_at(art, pos).with_max_width(max_w));
                ctx.state.ui_dirty = true;
            }
        }
        EvalKind::SnapCursor => handle_snap_cursor(ctx, val_str),
        EvalKind::CaretRect => handle_caret_rect(ctx, val_str),
        EvalKind::YankUnderCursor => {
            if !val_str.is_empty() {
                emit_osc52(ctx.extra_out, val_str);
                ctx.state.last_yank = Some(val_str.to_string());
                ctx.state.set_notice("Copied");
            }
        }
        EvalKind::OpenLinkNewTab {
            fallback_pos: (x, y),
        } => {
            if !val_str.is_empty() {
                let _ = ctx
                    .chrome
                    .send("Target.createTarget", json!({ "url": val_str }), None);
            } else if let Some(sid) = ctx.state.tabs.active_session_id() {
                click_at(ctx.chrome, sid, x, y, "middle");
            }
        }
        EvalKind::StuckProbe => {
            if ctx.state.stuck_probe.as_ref().map(|p| p.eval_id) == Some(id) {
                ctx.state.stuck_probe = None;
            }
        }
    }
}

fn handle_focus_input_eval(ctx: &mut CdpCtx<'_>, val_str: &str) {
    let grid = ctx.grid_metrics();
    let alphabet = ctx.state.config.hints_alphabet_chars();
    let Some(sess) = HintSession::from_json_with_alphabet(val_str, false, false, grid, &alphabet)
    else {
        ctx.state.set_notice("No visible inputs");
        return;
    };
    if sess.targets.len() == 1 {
        let t = &sess.targets[0];
        if let Some(sid) = ctx.state.tabs.active_session_id() {
            click_at(ctx.chrome, sid, t.x, t.y, "left");
        }
        ctx.state.mode = Mode::Insert;
    } else {
        ctx.state.hints = Some(sess);
        ctx.state.mode = Mode::Hints;
    }
    ctx.state.ui_dirty = true;
}

fn handle_check_insert_eval(ctx: &mut CdpCtx<'_>, val_str: &str) {
    if val_str == "1" {
        if matches!(ctx.state.mode, Mode::Pointer | Mode::Caret) {
            ctx.state.cursor.encode_hide(ctx.extra_out);
            ctx.state.caret_selection = SelectionMode::None;
        }
        ctx.state.mode = Mode::Insert;
        ctx.state.ui_dirty = true;
    } else if ctx.state.mode == Mode::Normal {
        ctx.state.set_notice("No input focused (use gi or b)");
    }
}

fn handle_read_input_for_editor(state: &mut AppState, val_str: &str) {
    match serde_json::from_str::<EditorInputPayload>(val_str) {
        Ok(p) => {
            state.pending_editor = Some(PendingEditor::Input {
                kind: p.kind,
                value: p.value,
            });
        }
        Err(_) => state.set_notice("No editable input focused"),
    }
}

fn open_link_picker(state: &mut AppState, val_str: &str) {
    let links = hints::parse_links_json(val_str);
    if links.is_empty() {
        state.set_notice("No links found");
        return;
    }
    let items: Vec<PickerItem<PickerPayload>> = links
        .into_iter()
        .map(|l| {
            let mut preview = l.title.clone();
            if !l.href.is_empty() {
                preview.push_str("\n\nTarget: ");
                preview.push_str(&l.href);
            }
            if !l.alt.is_empty() {
                preview.push_str("\n\nAlt: ");
                preview.push_str(&l.alt);
            }
            PickerItem {
                id: PickerPayload::Link {
                    idx: l.idx,
                    href: l.href.clone(),
                },
                title: l.title,
                subtitle: l.href,
                aliases: Vec::new(),
                right_badge: None,
                active_marker: false,
                thumbnail: None,
                preview_text: Some(preview),
            }
        })
        .collect();
    state.overlay = Overlay::Picker(PickerState::new("Links", items).with_compact_list());
    state.ui_dirty = true;
}

fn open_outline_picker(state: &mut AppState, val_str: &str) {
    let outline = hints::parse_outline_json(val_str);
    if outline.is_empty() {
        state.set_notice("No headings or landmarks found");
        return;
    }
    let items: Vec<PickerItem<PickerPayload>> = outline
        .into_iter()
        .map(|o| {
            let mut preview = o.title.trim().to_string();
            if !o.subtitle.is_empty() {
                preview.push('\n');
                preview.push_str(&o.subtitle);
            }
            if !o.preview.is_empty() {
                preview.push_str("\n\n");
                preview.push_str(&o.preview);
            }
            PickerItem {
                id: PickerPayload::Outline { idx: o.idx },
                title: o.title,
                subtitle: o.subtitle,
                aliases: Vec::new(),
                right_badge: None,
                active_marker: false,
                thumbnail: None,
                preview_text: Some(preview),
            }
        })
        .collect();
    state.overlay = Overlay::Picker(PickerState::new("Outline", items).with_compact_list());
    state.ui_dirty = true;
}

fn handle_text_jump_eval(ctx: &mut CdpCtx<'_>, gen: u64, val_str: &str) {
    let matches_gen = ctx.state.jump.as_ref().is_some_and(|js| js.gen == gen);
    if !matches_gen {
        return;
    }
    let (cands, sx, sy) = hints::parse_jump_candidates_json(val_str);
    if let Some(ref mut js) = ctx.state.jump {
        js.candidates = Some(cands);
        js.scroll_x = sx;
        js.scroll_y = sy;
    }
    apply_jump_recompute(
        ctx.state,
        ctx.chrome,
        ctx.term_size,
        ctx.scale,
        ctx.extra_out,
    );
}

fn update_live_search_picker(state: &mut AppState, gen: u64, val_str: &str) {
    if gen != state.live_search_gen || !state.live_search_active {
        return;
    }
    let Overlay::Picker(ref mut p) = state.overlay else {
        return;
    };
    let matches = hints::parse_search_matches_json(val_str);
    let items: Vec<PickerItem<PickerPayload>> = matches
        .into_iter()
        .map(|m| {
            format_search_picker_item(
                PickerPayload::SearchMatch {
                    node_idx: m.node_idx,
                    utf16_start: m.utf16_start,
                    utf16_len: m.utf16_len,
                },
                SearchItemMeta {
                    pct: m.pct,
                    word: &m.word,
                    heading: &m.heading,
                    para: &m.para,
                    count: m.count,
                },
            )
        })
        .collect();
    p.set_raw_items(items);
    state.ui_dirty = true;
}

fn handle_reader_eval(ctx: &mut CdpCtx<'_>, text_mode: bool, val_str: &str) {
    let Some(article) = ExtractedArticle::from_json(val_str) else {
        ctx.state.set_notice("Could not extract readable article");
        return;
    };
    let pos = article.scroll_pos.clone();
    ctx.state.last_reader_article = Some(article.clone());
    if text_mode {
        if ctx.state.reader_overlay_active {
            if let Some(sid) = ctx.state.tabs.active_session_id() {
                let _ = ctx.chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": reader::reader_overlay_remove_js(true) }),
                    Some(sid),
                );
            }
            ctx.state.reader_overlay_active = false;
        }
        ctx.state.overlay = Overlay::Reader(
            ReaderState::new_at(article, pos).with_max_width(ctx.state.config.reader.max_width),
        );
        ctx.state.ui_dirty = true;
    } else if let Some(sid) = ctx.state.tabs.active_session_id() {
        let expr = reader::reader_overlay_mount_js(
            &article,
            Some(&pos),
            &ctx.state.term_colors,
            ctx.state.config.reader.html_max_width_ch,
            ctx.state.config.reader.html_font_size_px,
        );
        let _ = ctx
            .chrome
            .send("Runtime.evaluate", json!({ "expression": expr }), Some(sid));
        ctx.state.reader_overlay_active = true;
        ctx.state
            .set_notice("Reader overlay (Esc/gR: exit, Tab/gr: text reader)");
    }
}

fn handle_snap_cursor(ctx: &mut CdpCtx<'_>, val_str: &str) {
    let Ok(pt) = serde_json::from_str::<PointPayload>(val_str) else {
        return;
    };
    ctx.state.cursor.x = pt.x as i32;
    ctx.state.cursor.y = pt.y as i32;
    let (cw, ch) = ctx.term_size.cell_px();
    ctx.state.cursor.encode_show(
        cw,
        ch,
        ctx.state.row_offset(),
        effective_scale(ctx.scale, ctx.state.zoom_pct),
        ctx.extra_out,
    );
    if let Some((ax, ay)) = ctx.state.cursor.anchor {
        if let Some(sid) = ctx.state.tabs.active_session_id() {
            update_pointer_selection(
                ctx.chrome,
                sid,
                ax,
                ay,
                ctx.state.cursor.x,
                ctx.state.cursor.y,
                ctx.state.cursor.selection_mode == SelectionMode::Line,
            );
        }
    }
    ctx.state.ui_dirty = true;
}

fn handle_caret_rect(ctx: &mut CdpCtx<'_>, val_str: &str) {
    let Ok(pt) = serde_json::from_str::<PointPayload>(val_str) else {
        return;
    };
    ctx.state.cursor.x = pt.x as i32;
    ctx.state.cursor.y = pt.y as i32;
    if let Some(h) = pt.h {
        if h >= 6 {
            ctx.state.caret_height = h as i32;
        }
    }
    if ctx.state.mode == Mode::Caret {
        let (cw, ch) = ctx.term_size.cell_px();
        ctx.state.cursor.encode_show_caret(
            cw,
            ch,
            ctx.state.row_offset(),
            effective_scale(ctx.scale, ctx.state.zoom_pct),
            ctx.state.caret_height,
            ctx.extra_out,
        );
        ctx.state.ui_dirty = true;
    }
}

fn handle_cdp_event(ctx: &mut CdpCtx<'_>, msg: &mut Value) -> Result<(), String> {
    let Some(method) = msg
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return Ok(());
    };
    let msg_sid = msg
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_string);

    match method.as_str() {
        "Target.targetCreated" => handle_target_created(ctx, msg)?,
        "Target.targetInfoChanged" => handle_target_info_changed(ctx, msg),
        "Target.targetDestroyed" => handle_target_destroyed(ctx, msg),
        "Page.screencastFrame" => handle_screencast_frame(ctx, msg_sid, msg),
        "Page.frameNavigated" => handle_frame_navigated(ctx, msg_sid.as_deref(), msg),
        "Page.loadEventFired" | "Page.frameStoppedLoading" => {
            handle_page_loaded(ctx, &method, msg_sid.as_deref());
        }
        "Page.javascriptDialogOpening" => handle_javascript_dialog(ctx, msg),
        "Page.fileChooserOpened" => ctx.state.set_notice("File chooser blocked"),
        "Runtime.bindingCalled" => handle_binding_called(ctx, msg_sid.as_deref(), msg),
        _ => {}
    }
    Ok(())
}

fn handle_target_created(ctx: &mut CdpCtx<'_>, msg: &Value) -> Result<(), String> {
    let Some(raw_info) = msg.pointer("/params/targetInfo") else {
        return Ok(());
    };
    let Ok(info) = serde_json::from_value::<TargetInfo>(raw_info.clone()) else {
        return Ok(());
    };
    if info.target_type != "page" || ctx.state.tabs.find_by_target(&info.target_id).is_some() {
        return Ok(());
    }
    if let Some((rgb, w, h)) = ctx.layers.prev_frame() {
        ctx.state.tabs.update_active_thumbnail(rgb, w, h);
    }
    if let Some(old_sid) = ctx.state.tabs.active_session_id() {
        let _ = ctx
            .chrome
            .send("Page.stopScreencast", json!({}), Some(old_sid));
    }
    ctx.chrome.flush_and_clear_acks();
    let tid = info.target_id.clone();
    ctx.state.reader_overlay_active = false;
    ctx.state.last_reader_article = None;
    ctx.state
        .tabs
        .add_tab(info.target_id, info.url, info.title, info.opener_id, true);
    reset_viewport_graphics(
        ctx.state,
        ctx.layers,
        ctx.term_size,
        ctx.scale,
        ctx.extra_out,
    );
    attach_target(ctx.state, ctx.chrome, &tid)?;
    ctx.state.ui_dirty = true;
    Ok(())
}

fn handle_target_info_changed(ctx: &mut CdpCtx<'_>, msg: &Value) {
    let Some(raw_info) = msg.pointer("/params/targetInfo") else {
        return;
    };
    let Ok(info) = serde_json::from_value::<TargetInfo>(raw_info.clone()) else {
        return;
    };
    let Some(idx) = ctx.state.tabs.find_by_target(&info.target_id) else {
        return;
    };
    if !info.title.is_empty() && ctx.state.tabs.tabs[idx].title != info.title {
        ctx.state.tabs.tabs[idx].title = info.title;
        ctx.state.ui_dirty = true;
    }
    if !info.url.is_empty() && ctx.state.tabs.tabs[idx].url != info.url {
        ctx.state.tabs.tabs[idx].url = info.url;
        ctx.state.ui_dirty = true;
    }
}

fn handle_target_destroyed(ctx: &mut CdpCtx<'_>, msg: &Value) {
    let Some(tid) = msg.pointer("/params/targetId").and_then(Value::as_str) else {
        return;
    };
    let Some(idx) = ctx.state.tabs.find_by_target(tid) else {
        return;
    };
    let was_active = idx == ctx.state.tabs.active_idx;
    ctx.state.tabs.remove_tab(idx);
    if ctx.state.tabs.is_empty() {
        ctx.state.quit = true;
    } else if was_active {
        activate_current_tab_screencast(
            ctx.state,
            ctx.chrome,
            ctx.term_size,
            ctx.scale,
            ctx.wt,
            ctx.layers,
            ctx.extra_out,
        );
    }
    ctx.state.ui_dirty = true;
}

fn handle_screencast_frame(ctx: &mut CdpCtx<'_>, active_sid: Option<String>, msg: &mut Value) {
    let frame_id = msg.pointer("/params/sessionId").and_then(Value::as_i64);
    if active_sid.as_deref() != ctx.state.tabs.active_session_id() {
        if let (Some(sid), Some(fid)) = (active_sid, frame_id) {
            let _ = ctx.chrome.send(
                "Page.screencastFrameAck",
                json!({ "sessionId": fid }),
                Some(&sid),
            );
        }
        return;
    }

    let now = Instant::now();
    ctx.state.last_cdp_frame_at = now;
    ctx.state.screencast.on_cdp_frame_arrived(now);
    ctx.state.pending_load_check = None;
    let active_sid = active_sid.unwrap_or_default();
    if let Some(fid) = frame_id {
        ctx.chrome.ack_queue.push_back((active_sid.clone(), fid));
    }

    let meta: ScreencastMetadata = msg
        .pointer("/params/metadata")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let sy = meta.scroll_offset_y.map(|v| v.round() as i32);

    if let Some(ref hs) = ctx.state.hints {
        let sx = meta
            .scroll_offset_x
            .map(|v| v.round() as i32)
            .unwrap_or(hs.scroll_x);
        let hint_sy = sy.unwrap_or(hs.scroll_y);
        if (sx - hs.scroll_x).abs() > 2 || (hint_sy - hs.scroll_y).abs() > 2 {
            ctx.state.hints = None;
            ctx.state.mode = Mode::Normal;
            ctx.state.ui_dirty = true;
        }
    }

    // Move the multi-MB base64 payload out of the JSON tree without cloning.
    let data_b64 = msg
        .pointer_mut("/params/data")
        .and_then(|v| match v.take() {
            Value::String(s) => Some(s),
            _ => None,
        });
    if let Some(data_b64) = data_b64 {
        if crate::trace::is_enabled() {
            crate::trace::log(
                "cdp_frame",
                json!({
                    "frame_id": frame_id,
                    "b64_len": data_b64.len(),
                    "scroll_y": sy,
                    "dev_w": meta.device_width,
                    "dev_h": meta.device_height,
                }),
            );
        }
        *ctx.newest_frame = Some((ctx.state.frame_gen, active_sid, data_b64, sy));
    }
}

fn handle_frame_navigated(ctx: &mut CdpCtx<'_>, msg_sid: Option<&str>, msg: &Value) {
    if msg.pointer("/params/frame/parentId").is_some() {
        return;
    }
    let (Some(sid), Some(u)) = (
        msg_sid,
        msg.pointer("/params/frame/url").and_then(Value::as_str),
    ) else {
        return;
    };
    if let Some(idx) = ctx.state.tabs.find_by_session(sid) {
        ctx.state.tabs.tabs[idx].url = u.to_string();
        ctx.state.ui_dirty = true;
    }
    if Some(sid) == ctx.state.tabs.active_session_id() {
        ctx.state.last_scroll_y = None;
        ctx.state.has_selection = false;
        ctx.state.reader_overlay_active = false;
        ctx.state.last_reader_article = None;
        ctx.state.screencast.clear_streak();
    }
}

fn handle_page_loaded(ctx: &mut CdpCtx<'_>, method: &str, msg_sid: Option<&str>) {
    if crate::trace::is_enabled() {
        crate::trace::log(
            "cdp_load",
            json!({ "method": method, "session_id": msg_sid }),
        );
    }
    let Some(sid) = msg_sid else {
        return;
    };
    if Some(sid) == ctx.state.tabs.active_session_id() {
        ctx.state.pending_load_check = Some(Instant::now());
    }
    if let Some(idx) = ctx.state.tabs.find_by_session(sid) {
        ctx.state.tabs.tabs[idx].loading = false;
        ctx.state.ui_dirty = true;
    }
    if let Ok(eid) = ctx.chrome.send(
        "Runtime.evaluate",
        json!({ "expression": "document.title", "returnByValue": true }),
        Some(sid),
    ) {
        ctx.state.pending_evals.insert(eid, EvalKind::Title);
    }
    inject_start_page_hints(ctx, sid);
}

fn inject_start_page_hints(ctx: &mut CdpCtx<'_>, sid: &str) {
    let is_start = ctx
        .state
        .tabs
        .find_by_session(sid)
        .is_some_and(|idx| ctx.state.tabs.tabs[idx].url == ctx.state.start_page_url);
    if !is_start {
        return;
    }
    let default_ctx = AppContext::default();
    let specs = [
        (CommandId::Open, "open"),
        (CommandId::LinkJump, "jump"),
        (CommandId::JumpToCaret, "caret"),
        (CommandId::TabPicker, "tabs"),
        (CommandId::OpenCommandPicker, "commands"),
    ];
    let items: Vec<(String, &str)> = specs
        .into_iter()
        .filter_map(|(cmd, label)| {
            let bindings = ctx.state.keymap.bindings_for(cmd, &default_ctx);
            let primary = bindings
                .iter()
                .find(|b| b.label.is_empty())
                .or_else(|| bindings.first())?;
            Some((primary.keys.clone(), label))
        })
        .collect();
    let expr = profile::start_page_hints_js(&items);
    let _ = ctx
        .chrome
        .send("Runtime.evaluate", json!({ "expression": expr }), Some(sid));
}

fn handle_javascript_dialog(ctx: &mut CdpCtx<'_>, msg: &Value) {
    let Some(raw) = msg.get("params") else {
        return;
    };
    let params = serde_json::from_value::<JavascriptDialogParams>(raw.clone()).unwrap_or(
        JavascriptDialogParams {
            kind: default_dialog_type(),
            message: String::new(),
            default_prompt: String::new(),
        },
    );
    ctx.state.overlay = Overlay::Dialog(DialogState::new(
        params.kind,
        params.message,
        params.default_prompt,
    ));
    ctx.state.ui_dirty = true;
}

fn handle_binding_called(ctx: &mut CdpCtx<'_>, msg_sid: Option<&str>, msg: &Value) {
    let Some(raw) = msg.get("params") else {
        return;
    };
    let Ok(params) = serde_json::from_value::<BindingCalledParams>(raw.clone()) else {
        return;
    };
    match params.name.as_str() {
        "__chrominal_copy" if !params.payload.is_empty() => {
            emit_osc52(ctx.extra_out, &params.payload);
            ctx.state.last_yank = Some(params.payload);
            ctx.state.set_notice("Copied");
        }
        "__chrominal_notice" if !params.payload.is_empty() => {
            ctx.state.set_notice(params.payload);
        }
        "__chrominal_contextmenu" if !params.payload.is_empty() => {
            open_context_menu(ctx.state, &params.payload, ctx.term_size, ctx.scale);
        }
        "__chrominal_selection" => {
            ctx.state.has_selection = params.payload == "1";
        }
        "__chrominal_scroll" => {
            if msg_sid == ctx.state.tabs.active_session_id() {
                if let Ok(pct) = params.payload.parse::<u8>() {
                    let pct = pct.min(100);
                    if ctx.state.scroll_pct != pct {
                        ctx.state.scroll_pct = pct;
                        ctx.state.ui_dirty = true;
                    }
                }
            }
        }
        "__chrominal_focus" if ctx.state.mode != Mode::Browser => {
            let editable = params.payload == "1";
            if editable && matches!(ctx.state.mode, Mode::Normal | Mode::Pointer | Mode::Caret) {
                if matches!(ctx.state.mode, Mode::Pointer | Mode::Caret) {
                    ctx.state.cursor.encode_hide(ctx.extra_out);
                    ctx.state.caret_selection = SelectionMode::None;
                }
                ctx.state.mode = Mode::Insert;
                ctx.state.ui_dirty = true;
            } else if !editable && ctx.state.mode == Mode::Insert {
                ctx.state.mode = Mode::Normal;
                ctx.state.ui_dirty = true;
            }
        }
        _ => {}
    }
}
