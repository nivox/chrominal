use serde_json::{json, Value};

use super::commands::execute_command;
use super::state::{AppState, CookieReqKind};
use super::ui::{open_url_from_picker, refresh_live_search_picker};
use super::viewport::{activate_current_tab_screencast, switch_to_tab};
use crate::engine::host::ChromeClient;
use crate::engine::window::WindowTracker;
use crate::hints;
use crate::input::commands::{command_spec, find_command_exact, CommandId};
use crate::input::mode::{Overlay, PickerPayload};
use crate::profile;
use crate::term::input::{KeyCode, KeyEvent};
use crate::term::layers::Layers;
use crate::term::size::TermSize;
use crate::ui::picker::{PickerItem, PickerState};

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_picker_key(
    state: &mut AppState,
    key: &KeyEvent,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    wt: &mut WindowTracker,
    layers: &mut Layers,
    extra_out: &mut Vec<u8>,
) {
    state.ui_dirty = true;
    match (&key.code, key.mods.ctrl) {
        (KeyCode::Esc, _) => {
            if let Overlay::Picker(ref mut p) = state.overlay {
                p.cleanup_previews(extra_out);
            }
            state.open_picker_new_tab = None;
            state.command_picker_ctx = None;
            state.live_search_active = false;
            if let Some(r) = state.suspended_reader.take() {
                state.overlay = Overlay::Reader(r);
            } else {
                state.overlay = Overlay::None;
            }
        }
        (KeyCode::Tab, false) => {
            if state.command_picker_ctx.is_some() {
                if let Overlay::Picker(ref mut p) = state.overlay {
                    if let Some(PickerPayload::Command(cmd_id)) =
                        p.selected_item().map(|i| i.id.clone())
                    {
                        let spec = command_spec(cmd_id);
                        p.query = if spec.args.is_empty() {
                            spec.name.to_string()
                        } else {
                            format!("{} ", spec.name)
                        };
                        p.selected = 0;
                        p.refilter();
                    }
                }
            } else if state.open_picker_new_tab.is_some() {
                if let Overlay::Picker(ref mut p) = state.overlay {
                    if let Some(PickerPayload::Bookmark { url, .. }) =
                        p.selected_item().map(|i| i.id.clone())
                    {
                        p.query = url;
                        p.selected = 0;
                        p.refilter();
                    }
                }
            }
        }
        (KeyCode::Char('o'), true) => {
            if let Some(new_tab) = state.open_picker_new_tab.take() {
                let raw_query = if let Overlay::Picker(ref mut p) = state.overlay {
                    let q = p.query.trim().to_string();
                    p.cleanup_previews(extra_out);
                    q
                } else {
                    String::new()
                };
                state.overlay = Overlay::None;
                if !raw_query.is_empty() {
                    open_url_from_picker(state, chrome, &raw_query, new_tab);
                }
            }
        }
        (KeyCode::Enter, _) => {
            let (selected, raw_query) = if let Overlay::Picker(ref mut p) = state.overlay {
                let id = p.selected_item().map(|i| i.id.clone());
                let q = p.query.trim().to_string();
                p.cleanup_previews(extra_out);
                (id, q)
            } else {
                (None, String::new())
            };
            let open_new_tab = state.open_picker_new_tab.take();
            let cmd_ctx = state.command_picker_ctx.take();
            state.overlay = Overlay::None;
            if let Some(ctx) = cmd_ctx {
                let (cmd_token, arg_part) = raw_query
                    .split_once(char::is_whitespace)
                    .map(|(c, a)| (c, a.trim()))
                    .unwrap_or((raw_query.as_str(), ""));
                let cmd_id = if !cmd_token.is_empty() {
                    find_command_exact(cmd_token, &ctx)
                        .map(|s| s.id)
                        .or(match selected {
                            Some(PickerPayload::Command(id)) => Some(id),
                            _ => None,
                        })
                } else {
                    match selected {
                        Some(PickerPayload::Command(id)) => Some(id),
                        _ => None,
                    }
                };
                if let Some(id) = cmd_id {
                    if state.suspended_reader.is_some()
                        && !matches!(
                            id,
                            CommandId::Help
                                | CommandId::Shortcuts
                                | CommandId::TabPicker
                                | CommandId::Find
                                | CommandId::YankUrl
                                | CommandId::Bookmark
                                | CommandId::ToggleTopBar
                                | CommandId::TogglePerfBar
                        )
                    {
                        state.suspended_reader = None;
                    }
                    execute_command(
                        state, id, arg_part, 1, chrome, term_size, scale, wt, layers, extra_out,
                    );
                    if matches!(state.overlay, Overlay::None) {
                        if let Some(r) = state.suspended_reader.take() {
                            state.overlay = Overlay::Reader(r);
                        }
                    }
                } else {
                    if !cmd_token.is_empty() {
                        state.set_notice(format!("Unknown command: :{cmd_token}"));
                    }
                    if let Some(r) = state.suspended_reader.take() {
                        state.overlay = Overlay::Reader(r);
                    }
                }
                return;
            }
            match selected {
                Some(PickerPayload::Tab(tid)) => {
                    if let Some(idx) = state.tabs.find_by_target(&tid) {
                        if idx == state.tabs.active_idx {
                            if let Some(r) = state.suspended_reader.take() {
                                state.overlay = Overlay::Reader(r);
                            }
                        } else {
                            state.suspended_reader = None;
                            switch_to_tab(
                                state, idx, chrome, term_size, scale, wt, layers, extra_out,
                            );
                        }
                    }
                }
                Some(PickerPayload::Link { idx, .. }) => {
                    if let Some(sid) = state.tabs.active_session_id().map(str::to_string) {
                        let expr = format!(
                            "(() => {{ const el = (window.__chrominal_links || [])[{idx}]; if (!el) return; el.scrollIntoView({{ block: 'center', inline: 'nearest' }}); el.click(); }})()"
                        );
                        let _ = chrome.send(
                            "Runtime.evaluate",
                            json!({ "expression": expr }),
                            Some(&sid),
                        );
                    }
                }
                Some(PickerPayload::Outline { idx }) => {
                    if let Some(sid) = state.tabs.active_session_id().map(str::to_string) {
                        let expr = format!(
                            "(() => {{ const el = (window.__chrominal_outline || [])[{idx}]; if (!el) return; el.scrollIntoView({{ block: 'start', inline: 'nearest', behavior: 'instant' }}); }})()"
                        );
                        let _ = chrome.send(
                            "Runtime.evaluate",
                            json!({ "expression": expr }),
                            Some(&sid),
                        );
                    }
                }
                Some(PickerPayload::Bookmark { url, new_tab }) => {
                    open_url_from_picker(state, chrome, &url, new_tab);
                }
                Some(PickerPayload::SearchMatch {
                    node_idx,
                    utf16_start,
                    utf16_len,
                }) => {
                    if !raw_query.is_empty() {
                        state.last_search = raw_query;
                    }
                    if let Some(sid) = state.tabs.active_session_id().map(str::to_string) {
                        let expr = hints::search_jump_js(node_idx, utf16_start, utf16_len);
                        let _ = chrome.send(
                            "Runtime.evaluate",
                            json!({ "expression": expr }),
                            Some(&sid),
                        );
                    }
                    state.live_search_active = false;
                }
                Some(PickerPayload::ReaderSearchMatch { line_idx }) => {
                    state.live_search_active = false;
                    if let Some(mut r) = state.suspended_reader.take() {
                        let page_h = term_size.rows.saturating_sub(2).max(1) as usize;
                        r.search_query = raw_query;
                        r.jump_to_line(line_idx, page_h);
                        state.overlay = Overlay::Reader(r);
                    }
                }
                Some(PickerPayload::Cookie { .. })
                | Some(PickerPayload::Command(_))
                | Some(PickerPayload::ShortcutAction)
                | None => {
                    let was_live_search = state.live_search_active;
                    state.live_search_active = false;
                    if let Some(mut r) = state.suspended_reader.take() {
                        if was_live_search {
                            if raw_query.is_empty() {
                                r.clear_search();
                            } else {
                                r.search_query = raw_query;
                                r.current_match_line = None;
                                state.set_notice("Pattern not found");
                            }
                        }
                        state.overlay = Overlay::Reader(r);
                    } else if let Some(new_tab) = open_new_tab {
                        if !raw_query.is_empty() {
                            open_url_from_picker(state, chrome, &raw_query, new_tab);
                        }
                    }
                }
            }
        }
        (KeyCode::Char('t'), true) => {
            let selected = if let Overlay::Picker(ref mut p) = state.overlay {
                let id = p.selected_item().map(|i| i.id.clone());
                p.cleanup_previews(extra_out);
                id
            } else {
                None
            };
            if let Some(PickerPayload::Link { href, .. }) = selected {
                state.overlay = Overlay::None;
                if !href.is_empty() {
                    let _ = chrome.send("Target.createTarget", json!({ "url": href }), None);
                } else {
                    state.set_notice("Selected element has no URL");
                }
            }
        }
        (KeyCode::Down, _) | (KeyCode::Char('n'), true) | (KeyCode::Char('j'), true) => {
            if let Overlay::Picker(ref mut p) = state.overlay {
                p.move_down();
            }
        }
        (KeyCode::Up, _) | (KeyCode::Char('p'), true) | (KeyCode::Char('k'), true) => {
            if let Overlay::Picker(ref mut p) = state.overlay {
                p.move_up();
            }
        }
        (KeyCode::Char('d'), true) | (KeyCode::Char('x'), true) => {
            let delete_domain = matches!(key.code, KeyCode::Char('x'));
            let kind = if let Overlay::Picker(ref p) = state.overlay {
                p.selected_item().map(|i| i.id.clone())
            } else {
                None
            };
            match kind {
                Some(PickerPayload::Bookmark { url, .. }) => {
                    if let Overlay::Picker(ref mut p) = state.overlay {
                        p.remove_selected();
                    }
                    let _ = profile::remove_bookmark(&state.profile_dir, &url);
                    state.set_notice("Removed bookmark");
                }
                Some(PickerPayload::Cookie { name, domain, path }) => {
                    let sid = state.tabs.active_session_id().map(str::to_string);
                    if delete_domain {
                        let removed = if let Overlay::Picker(ref mut p) = state.overlay {
                            p.remove_where(|item| {
                                matches!(&item.id, PickerPayload::Cookie { domain: d, .. } if *d == domain)
                            })
                        } else {
                            Vec::new()
                        };
                        let count = removed.len();
                        if let Some(ref s) = sid {
                            for item in removed {
                                if let PickerPayload::Cookie {
                                    name: n,
                                    domain: d,
                                    path: pth,
                                } = item.id
                                {
                                    let _ = chrome.send(
                                        "Network.deleteCookies",
                                        json!({ "name": n, "domain": d, "path": pth }),
                                        Some(s),
                                    );
                                }
                            }
                        }
                        state.set_notice(format!("Deleted {count} cookies for {domain}"));
                    } else {
                        if let Overlay::Picker(ref mut p) = state.overlay {
                            p.remove_selected();
                        }
                        if let Some(ref s) = sid {
                            let _ = chrome.send(
                                "Network.deleteCookies",
                                json!({ "name": name, "domain": domain, "path": path }),
                                Some(s),
                            );
                        }
                        state.set_notice("Deleted cookie");
                    }
                }
                Some(PickerPayload::Tab(_)) => {
                    let removed_id = if let Overlay::Picker(ref mut p) = state.overlay {
                        p.cleanup_previews(extra_out);
                        match p.remove_selected().map(|i| i.id) {
                            Some(PickerPayload::Tab(tid)) => Some(tid),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if let Some(tid) = removed_id {
                        let _ = chrome.send("Target.closeTarget", json!({ "targetId": tid }), None);
                        if let Some(idx) = state.tabs.find_by_target(&tid) {
                            let was_active = idx == state.tabs.active_idx;
                            state.tabs.remove_tab(idx);
                            if state.tabs.is_empty() {
                                state.overlay = Overlay::None;
                                state.quit = true;
                            } else if was_active {
                                activate_current_tab_screencast(
                                    state, chrome, term_size, scale, wt, layers, extra_out,
                                );
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        (KeyCode::Backspace, _) => {
            if let Overlay::Picker(ref mut p) = state.overlay {
                p.backspace();
            }
            refresh_live_search_picker(state, chrome);
        }
        (KeyCode::Char(ch), false) if !key.mods.alt => {
            if let Overlay::Picker(ref mut p) = state.overlay {
                p.push_char(*ch);
            }
            refresh_live_search_picker(state, chrome);
        }
        _ => {}
    }
}

pub(super) fn handle_cookies_command(state: &mut AppState, chrome: &mut ChromeClient, arg: &str) {
    let Some(sid) = state.tabs.active_session_id().map(str::to_string) else {
        return;
    };
    let trimmed = arg.trim();
    if trimmed.is_empty() {
        if let Ok(req_id) = chrome.send("Storage.getCookies", json!({}), Some(&sid)) {
            state.pending_cookies.insert(req_id, CookieReqKind::Picker);
        }
        return;
    }
    let mut parts = trimmed.split_whitespace();
    match parts.next() {
        Some("clear") => {
            if let Some(domain_arg) = parts.next() {
                let target = if domain_arg == "." {
                    extract_host(state.active_url()).unwrap_or_default()
                } else {
                    domain_arg.trim_start_matches('.').to_ascii_lowercase()
                };
                if target.is_empty() {
                    state.set_notice("Could not determine domain");
                    return;
                }
                if let Ok(req_id) = chrome.send("Storage.getCookies", json!({}), Some(&sid)) {
                    state
                        .pending_cookies
                        .insert(req_id, CookieReqKind::ClearDomain(target));
                }
            } else {
                let _ = chrome.send("Storage.clearCookies", json!({}), Some(&sid));
                state.set_notice("Cleared all cookies");
            }
        }
        _ => state.set_notice("Usage: :cookies | :cookies clear [domain|.]"),
    }
}

pub(super) fn extract_host(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host_port = rest.split('/').next()?;
    let host = host_port.split(':').next()?;
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

pub(super) fn cookie_matches_domain(cookie_domain: &str, filter: &str) -> bool {
    let cd = cookie_domain.trim_start_matches('.').to_ascii_lowercase();
    let f = filter.trim_start_matches('.').to_ascii_lowercase();
    cd == f || cd.ends_with(&format!(".{f}")) || f.ends_with(&format!(".{cd}"))
}

pub(super) fn handle_cookies_response(
    state: &mut AppState,
    chrome: &mut ChromeClient,
    kind: CookieReqKind,
    msg: &Value,
) {
    let Some(cookies) = msg.pointer("/result/cookies").and_then(|v| v.as_array()) else {
        state.set_notice("No cookies returned");
        return;
    };
    match kind {
        CookieReqKind::ClearDomain(filter) => {
            let sid = state.tabs.active_session_id().map(str::to_string);
            let mut deleted = 0usize;
            if let Some(ref s) = sid {
                for c in cookies {
                    let domain = c.get("domain").and_then(|v| v.as_str()).unwrap_or("");
                    if !cookie_matches_domain(domain, &filter) {
                        continue;
                    }
                    let name = c.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let path = c.get("path").and_then(|v| v.as_str()).unwrap_or("/");
                    let _ = chrome.send(
                        "Network.deleteCookies",
                        json!({ "name": name, "domain": domain, "path": path }),
                        Some(s),
                    );
                    deleted += 1;
                }
            }
            state.set_notice(format!("Cleared {deleted} cookies for {filter}"));
        }
        CookieReqKind::Picker => {
            if cookies.is_empty() {
                state.set_notice("No cookies stored");
                return;
            }
            let mut items: Vec<PickerItem<PickerPayload>> = cookies
                .iter()
                .map(|c| {
                    let name = c.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let domain = c.get("domain").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let path = c.get("path").and_then(|v| v.as_str()).unwrap_or("/").to_string();
                    let val = c.get("value").and_then(|v| v.as_str()).unwrap_or("");
                    let http_only = c.get("httpOnly").and_then(|v| v.as_bool()).unwrap_or(false);
                    let secure = c.get("secure").and_then(|v| v.as_bool()).unwrap_or(false);
                    let same_site = c.get("sameSite").and_then(|v| v.as_str()).unwrap_or("None");
                    let session = c.get("session").and_then(|v| v.as_bool()).unwrap_or(false);
                    let expires = c.get("expires").and_then(|v| v.as_f64()).unwrap_or(-1.0);
                    let exp_str = if session || expires <= 0.0 {
                        "session".to_string()
                    } else {
                        format!("unix {:.0}", expires)
                    };
                    let val_preview: String = val.chars().take(160).collect();
                    let preview = format!(
                        "{name}\n\nTarget: {domain}{path}\nFlags: httpOnly={http_only}, secure={secure}, sameSite={same_site}\nExpires: {exp_str}\n\nValue: {val_preview}"
                    );
                    PickerItem {
                        id: PickerPayload::Cookie {
                            name: name.clone(),
                            domain: domain.clone(),
                            path,
                        },
                        title: format!("{domain}  {name}"),
                        subtitle: domain,
                        aliases: Vec::new(),
                        right_badge: None,
                        active_marker: false,
                        thumbnail: None,
                        preview_text: Some(preview),
                    }
                })
                .collect();
            items.sort_by(|a, b| a.title.cmp(&b.title));
            state.open_picker_new_tab = None;
            state.overlay = Overlay::Picker(
                PickerState::new("Cookies (Ctrl-D: del | Ctrl-X: del domain)", items)
                    .with_compact_list(),
            );
            state.ui_dirty = true;
        }
    }
}
