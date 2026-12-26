use std::time::Instant;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::Terminal;
use serde_json::json;

use super::screencast::ActiveFormat;
use super::state::{AppState, EvalKind, JumpDest};
use super::viewport::send_stuck_probe;
use crate::cli::ScreencastFormat;
use crate::engine::host::ChromeClient;
use crate::hints;
use crate::input::keymap;
use crate::input::mode::{Mode, Overlay, PickerPayload, SelectionMode};
use crate::profile;
use crate::ui::backend::AnsiBackend;
use crate::ui::bars::{self, BottomBarInfo, PerfBarInfo, PerfLayerInfo, TopBarInfo};
use crate::ui::dialog;
use crate::ui::picker::{PickerItem, PickerState};
use crate::ui::reader;

pub(super) fn open_tab_picker(state: &mut AppState) {
    let mru = state.tabs.mru_order();
    let items: Vec<PickerItem<PickerPayload>> = mru
        .into_iter()
        .map(|i| {
            let t = &state.tabs.tabs[i];
            let title = if t.title.is_empty() {
                t.url.clone()
            } else {
                t.title.clone()
            };
            PickerItem {
                id: PickerPayload::Tab(t.target_id.clone()),
                title,
                subtitle: t.url.clone(),
                aliases: Vec::new(),
                right_badge: None,
                active_marker: i == state.tabs.active_idx,
                thumbnail: t.thumbnail.clone(),
                preview_text: None,
            }
        })
        .collect();
    state.open_picker_new_tab = None;
    state.overlay = Overlay::Picker(PickerState::new("Tabs", items));
    state.ui_dirty = true;
}

pub(super) fn open_bookmark_picker(state: &mut AppState, new_tab: bool) {
    let bookmarks = profile::load_bookmarks(&state.profile_dir);
    let items: Vec<PickerItem<PickerPayload>> = bookmarks
        .into_iter()
        .map(|b| PickerItem {
            id: PickerPayload::Bookmark {
                url: b.url.clone(),
                new_tab,
            },
            title: b.title,
            subtitle: b.url,
            aliases: Vec::new(),
            right_badge: None,
            active_marker: false,
            thumbnail: None,
            preview_text: None,
        })
        .collect();
    let heading = if new_tab {
        "Open in New Tab — Enter: open | Tab: edit | Ctrl-O: typed | Ctrl-D: del"
    } else {
        "Open — Enter: open | Tab: edit | Ctrl-O: typed | Ctrl-D: del"
    };
    state.open_picker_new_tab = Some(new_tab);
    state.overlay = Overlay::Picker(PickerState::new(heading, items).without_preview());
    state.ui_dirty = true;
}

pub(super) fn open_url_from_picker(
    state: &mut AppState,
    chrome: &mut ChromeClient,
    raw: &str,
    new_tab: bool,
) {
    let sid = state.tabs.active_session_id().map(str::to_string);
    let url = keymap::normalize_url_with(raw, &state.config.browser.search_engine);
    if !new_tab {
        send_stuck_probe(state, chrome);
        navigate_url(chrome, sid.as_deref(), &url, false);
        if let Some(t) = state.tabs.active_mut() {
            t.url = url;
            t.loading = true;
        }
    } else {
        navigate_url(chrome, sid.as_deref(), &url, true);
    }
}

pub(super) struct SearchItemMeta<'a> {
    pub(super) pct: u8,
    pub(super) word: &'a str,
    pub(super) heading: &'a str,
    pub(super) para: &'a str,
    pub(super) count: usize,
}

pub(super) fn format_search_picker_item(
    id: PickerPayload,
    meta: SearchItemMeta<'_>,
) -> PickerItem<PickerPayload> {
    let section = if meta.heading.is_empty() {
        "Top of page"
    } else {
        meta.heading
    };
    let loc = if meta.count > 1 {
        format!("§ {section} ({}%, {} matches)", meta.pct, meta.count)
    } else {
        format!("§ {section} ({}%)", meta.pct)
    };
    let title = if meta.count > 1 {
        format!("{:>3}%  {} (×{})", meta.pct, meta.word, meta.count)
    } else {
        format!("{:>3}%  {}", meta.pct, meta.word)
    };
    PickerItem {
        id,
        title,
        subtitle: String::new(),
        aliases: Vec::new(),
        right_badge: None,
        active_marker: false,
        thumbnail: None,
        preview_text: Some(format!("{loc}\n\n{}", meta.para)),
    }
}

pub(super) fn refresh_live_search_picker(state: &mut AppState, chrome: &mut ChromeClient) {
    if !state.live_search_active {
        return;
    }
    state.live_search_gen = state.live_search_gen.wrapping_add(1);
    let gen = state.live_search_gen;
    let query = match state.overlay {
        Overlay::Picker(ref mut p) => {
            let q = p.query.trim().to_string();
            if q.is_empty() {
                p.set_raw_items(Vec::new());
            }
            q
        }
        _ => return,
    };
    if query.is_empty() {
        return;
    }
    if let Some(ref mut r) = state.suspended_reader {
        let matches = r.search_matches(&query);
        let items: Vec<PickerItem<PickerPayload>> = matches
            .into_iter()
            .map(|m| {
                format_search_picker_item(
                    PickerPayload::ReaderSearchMatch {
                        line_idx: m.line_idx,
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
        if let Overlay::Picker(ref mut p) = state.overlay {
            p.set_raw_items(items);
        }
        return;
    }
    if let Some(sid) = state.tabs.active_session_id().map(str::to_string) {
        let expr = hints::search_page_js(&query);
        if let Ok(eid) = chrome.send(
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": true }),
            Some(&sid),
        ) {
            state
                .pending_evals
                .insert(eid, EvalKind::LiveSearch { gen });
        }
    }
}

pub(super) fn navigate_url(
    chrome: &mut ChromeClient,
    session_id: Option<&str>,
    url: &str,
    new_tab: bool,
) {
    if new_tab {
        let _ = chrome.send("Target.createTarget", json!({ "url": url }), None);
    } else if let Some(sid) = session_id {
        let _ = chrome.send("Page.navigate", json!({ "url": url }), Some(sid));
    }
}

pub(crate) const CHECK_ACTIVE_EDITABLE_JS: &str = r#"
(() => {
  let el = document.activeElement;
  while (el && el.shadowRoot && el.shadowRoot.activeElement) el = el.shadowRoot.activeElement;
  if (!el) return '0';
  const tag = (el.tagName || '').toUpperCase();
  if (tag === 'TEXTAREA') return (!el.readOnly && !el.disabled) ? '1' : '0';
  if (tag === 'INPUT') {
    const t = (el.type || 'text').toLowerCase();
    const ok = !['button','submit','reset','checkbox','radio','file','image','range','color'].includes(t) && !el.readOnly && !el.disabled;
    return ok ? '1' : '0';
  }
  return el.isContentEditable ? '1' : '0';
})()
"#;

pub(crate) const READ_ACTIVE_INPUT_JS: &str = r#"
(() => {
  let el = document.activeElement;
  while (el && el.shadowRoot && el.shadowRoot.activeElement) el = el.shadowRoot.activeElement;
  if (!el) return '';
  const tag = (el.tagName || '').toUpperCase();
  if (tag === 'TEXTAREA' && !el.readOnly && !el.disabled) {
    return JSON.stringify({ kind: 'textarea', value: el.value || '' });
  }
  if (tag === 'INPUT' && !el.readOnly && !el.disabled) {
    const t = (el.type || 'text').toLowerCase();
    if (!['button','submit','reset','checkbox','radio','file','image','range','color'].includes(t)) {
      return JSON.stringify({ kind: 'input', value: el.value || '' });
    }
  }
  if (el.isContentEditable) {
    return JSON.stringify({ kind: 'contenteditable', value: el.innerText || '' });
  }
  return '';
})()
"#;

pub(crate) fn write_active_input_js(value: &str) -> String {
    let val_js = serde_json::to_string(value).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"
(() => {{
  let el = document.activeElement;
  while (el && el.shadowRoot && el.shadowRoot.activeElement) el = el.shadowRoot.activeElement;
  if (!el) return;
  const val = {val_js};
  const tag = (el.tagName || '').toUpperCase();
  if ((tag === 'TEXTAREA' || tag === 'INPUT') && !el.readOnly && !el.disabled) {{
    const proto = tag === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    const desc = Object.getOwnPropertyDescriptor(proto, 'value');
    if (desc && desc.set) desc.set.call(el, val);
    else el.value = val;
    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
    el.focus();
  }} else if (el.isContentEditable) {{
    el.focus();
    el.innerText = val;
    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
  }}
}})()
"#
    )
}

pub(super) fn run_window_find(
    chrome: &mut ChromeClient,
    session_id: Option<&str>,
    query: &str,
    backward: bool,
) {
    if let Some(sid) = session_id {
        let expr = hints::search_next_js(query, backward);
        let _ = chrome.send("Runtime.evaluate", json!({ "expression": expr }), Some(sid));
    }
}

pub(super) fn emit_osc52(out: &mut Vec<u8>, text: &str) {
    let b64 = BASE64.encode(text.as_bytes());
    out.extend_from_slice(format!("\x1b]52;c;{b64}\x1b\\").as_bytes());
}

pub(super) fn trigger_reader(state: &mut AppState, chrome: &mut ChromeClient, text_mode: bool) {
    let Some(sid) = state.tabs.active_session_id().map(str::to_string) else {
        return;
    };
    if !text_mode && state.reader_overlay_active {
        let _ = chrome.send(
            "Runtime.evaluate",
            json!({ "expression": reader::reader_overlay_remove_js(true) }),
            Some(&sid),
        );
        state.reader_overlay_active = false;
        state.set_notice("Exited reader mode");
        return;
    }
    if let Ok(eid) = chrome.send(
        "Runtime.evaluate",
        json!({ "expression": reader::reader_extract_js(), "returnByValue": true }),
        Some(&sid),
    ) {
        state
            .pending_evals
            .insert(eid, EvalKind::Reader { text_mode });
    }
}

pub(super) fn draw_ui(
    terminal: &mut Terminal<AnsiBackend>,
    state: &mut AppState,
    layout_scale: f64,
) {
    if let Overlay::Reader(ref mut r) = state.overlay {
        let km = &state.keymap;
        let _ = terminal.draw(|frame| {
            let area = frame.area();
            r.render(frame, area, km);
        });
        return;
    }
    if let (Some(ref mut r), Overlay::Picker(ref mut picker)) =
        (&mut state.suspended_reader, &mut state.overlay)
    {
        let km = &state.keymap;
        let _ = terminal.draw(|frame| {
            let area = frame.area();
            r.render(frame, area, km);
            picker.render(frame, area);
        });
        return;
    }
    if let (Some(ref mut r), Overlay::Help(ref mut help)) =
        (&mut state.suspended_reader, &mut state.overlay)
    {
        let km = &state.keymap;
        let _ = terminal.draw(|frame| {
            let area = frame.area();
            r.render(frame, area, km);
            help.render(frame, area);
        });
        return;
    }

    let prompt_opt = match &state.overlay {
        Overlay::Prompt(p) => Some(p.clone()),
        _ => None,
    };
    let right_info = if let Some((ref msg, _)) = state.status_notice {
        msg.clone()
    } else if matches!(state.mode, Mode::Pointer | Mode::Caret) {
        format!("({}, {})", state.cursor.x, state.cursor.y)
    } else {
        format!("{}%", state.scroll_pct)
    };
    let active_selection = match state.mode {
        Mode::Caret => state.caret_selection,
        Mode::Pointer => state.cursor.selection_mode,
        _ => SelectionMode::None,
    };
    let pending = if state.mode == Mode::Jump {
        if let Some(ref js) = state.jump {
            let kind = match js.dest {
                JumpDest::Link { new_tab: true } => "link+tab",
                JumpDest::Link { new_tab: false } => "link",
                JumpDest::Pointer => "pointer",
                JumpDest::Caret {
                    selection: SelectionMode::Char,
                    ..
                } => "visual",
                JumpDest::Caret {
                    selection: SelectionMode::Line,
                    ..
                } => "v-line",
                JumpDest::Caret {
                    selection: SelectionMode::None,
                    ..
                } => "caret",
            };
            format!("{kind}: {}_", js.query)
        } else {
            String::new()
        }
    } else {
        state.keymap.pending_display()
    };

    let perf_data = if state.show_perf_bar {
        Some(build_perf_bar_data(state, layout_scale))
    } else {
        None
    };

    let _ = terminal.draw(|frame| {
        let area = frame.area();
        let top_h = if state.show_top_bar { 1 } else { 0 };
        let perf_h = if state.show_perf_bar { 1 } else { 0 };
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(top_h),
                Constraint::Min(0),
                Constraint::Length(perf_h),
                Constraint::Length(1),
            ])
            .split(area);

        if state.show_top_bar {
            bars::render_top_bar(
                frame,
                chunks[0],
                &TopBarInfo {
                    title: state.active_title(),
                    url: state.active_url(),
                    loading: state.active_loading(),
                    spinner_tick: state.spinner_tick,
                    zoom_pct: state.zoom_pct,
                    tab_index: state.tabs.active_idx,
                    tab_count: state.tabs.len(),
                },
            );
        }

        if let Some(ref pd) = perf_data {
            bars::render_perf_bar(
                frame,
                chunks[2],
                &PerfBarInfo {
                    format_label: &pd.format_label,
                    format_is_jpeg: pd.format_is_jpeg,
                    format_suffix: pd.format_suffix,
                    fps: pd.snap.fps,
                    render_dpr: pd.render_dpr,
                    every_nth_frame: pd.every_nth_frame,
                    is_idle: pd.snap.is_idle,
                    layers: pd.snap.layers.map(|l| PerfLayerInfo {
                        mode: l.mode,
                        placed_count: l.placed_count,
                        kept_pct: l.kept_pct,
                        shifted_pct: l.shifted_pct,
                        replaced_pct: l.replaced_pct,
                    }),
                },
            );
        }

        bars::render_bottom_bar(
            frame,
            chunks[3],
            &BottomBarInfo {
                mode: state.mode,
                selection: active_selection,
                pending_keys: &pending,
                prompt: prompt_opt.as_ref(),
                right_info: &right_info,
            },
        );

        if let Overlay::Picker(ref mut picker) = state.overlay {
            picker.render(frame, area);
        } else if let Overlay::Dialog(ref dlg) = state.overlay {
            dialog::render_dialog(frame, area, dlg);
        } else if let Overlay::ContextMenu(ref menu) = state.overlay {
            menu.render(frame, area);
        } else if let Overlay::Help(ref mut help) = state.overlay {
            help.render(frame, area);
        }
    });
}

struct PerfBarData {
    format_label: String,
    format_is_jpeg: bool,
    format_suffix: &'static str,
    render_dpr: f64,
    every_nth_frame: u8,
    snap: super::perf::PerfSnapshot,
}

fn build_perf_bar_data(state: &mut AppState, layout_scale: f64) -> PerfBarData {
    let now = Instant::now();
    let snap = state.perf.snapshot(now);
    state.perf.record_rendered(snap, now);
    let fmt_suffix = if state.force_whole {
        "whole"
    } else if state.screencast.pref == ScreencastFormat::Auto {
        "auto"
    } else {
        ""
    };
    let (format_label, format_is_jpeg) = match state.screencast.active {
        ActiveFormat::Jpeg => (format!("JPG {}%", state.screencast.quality), true),
        ActiveFormat::Png => ("PNG".to_string(), false),
    };
    PerfBarData {
        format_label,
        format_is_jpeg,
        format_suffix: fmt_suffix,
        render_dpr: state.screencast.render_dpr(layout_scale, state.zoom_pct),
        every_nth_frame: state.screencast.every_nth_frame(),
        snap,
    }
}
