use std::collections::HashMap;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::Terminal;
use serde_json::{json, Value};

use crate::base64;
use crate::cli::CliArgs;
use crate::engine::cdp::{self, FrameDecoder};
use crate::engine::chrome::{self, ChromeProcess, WindowTracker};
use crate::hints::{self, HintSession};
use crate::input::keymap::{self, Action, NormalKeymap};
use crate::input::mode::{Mode, Overlay};
use crate::profile;
use crate::tabs::TabManager;
use crate::term::cursor::VisualCursor;
use crate::term::graphics::{self, CellRect, TempFrameDir};
use crate::term::input::{InputParser, KeyCode, KeyEvent, MouseEvent, MouseKind, TermEvent};
use crate::term::layers::{FrameView, Layers};
use crate::term::size::TermSize;
use crate::term::tty::{self, RawTty, WriterThread};
use crate::ui::backend::AnsiBackend;
use crate::ui::bars::{self, BottomBarInfo, TopBarInfo};
use crate::ui::dialog::{self, DialogState};
use crate::ui::picker::{PickerItem, PickerState};
use crate::ui::prompt::{PromptKind, PromptState};

const ZOOM_LEVELS: &[u16] = &[50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200];

pub fn step_zoom(current: u16, delta: i32) -> u16 {
    let idx = ZOOM_LEVELS.iter().position(|&z| z >= current).unwrap_or(5);
    let next = (idx as i32 + delta).clamp(0, (ZOOM_LEVELS.len() - 1) as i32) as usize;
    ZOOM_LEVELS[next]
}

pub fn zoomed_css_dims(width_px: u16, vp_height_px: u32, scale: f64, zoom_pct: u16) -> (u32, u32) {
    let factor = scale * (zoom_pct as f64 / 100.0);
    let w = ((width_px as f64) / factor).round().max(1.0) as u32;
    let h = ((vp_height_px as f64) / factor).round().max(1.0) as u32;
    (w, h)
}

struct StuckProbe {
    eval_id: u64,
    sent_at: Instant,
    session_id: String,
}

impl StuckProbe {
    fn is_timed_out(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.sent_at) >= Duration::from_secs(5)
    }
}

enum AppEvent {
    Term(TermEvent),
    Cdp(Value),
    CdpClosed,
    WriterIdle,
}

enum EvalKind {
    Title,
    Hints { new_tab: bool, yank: bool },
    SnapCursor,
    YankUnderCursor,
    StuckProbe,
}

struct AppState {
    mode: Mode,
    overlay: Overlay,
    keymap: NormalKeymap,
    tabs: TabManager,
    hints: Option<HintSession>,
    cursor: VisualCursor,
    show_top_bar: bool,
    spinner_tick: usize,
    zoom_pct: u16,
    scroll_pct: u8,
    status_notice: Option<(String, Instant)>,
    last_search: String,
    last_yank: Option<String>,
    pending_clip_open: Option<(bool, Instant)>,
    pending_attaches: HashMap<u64, String>,
    pending_evals: HashMap<u64, EvalKind>,
    stuck_probe: Option<StuckProbe>,
    initial_url: String,
    initial_navigated: bool,
    user_agent: Option<String>,
    ui_dirty: bool,
    quit: bool,
}

impl AppState {
    fn new(show_top_bar: bool, initial_url: &str) -> Self {
        Self {
            mode: Mode::Normal,
            overlay: Overlay::None,
            keymap: NormalKeymap::default(),
            tabs: TabManager::new(),
            hints: None,
            cursor: VisualCursor::new(),
            show_top_bar,
            spinner_tick: 0,
            zoom_pct: 100,
            scroll_pct: 0,
            status_notice: None,
            last_search: String::new(),
            last_yank: None,
            pending_clip_open: None,
            pending_attaches: HashMap::new(),
            pending_evals: HashMap::new(),
            stuck_probe: None,
            initial_url: initial_url.to_string(),
            initial_navigated: false,
            user_agent: None,
            ui_dirty: true,
            quit: false,
        }
    }

    fn set_notice(&mut self, msg: impl Into<String>) {
        self.status_notice = Some((msg.into(), Instant::now() + Duration::from_secs(3)));
        self.ui_dirty = true;
    }

    fn row_offset(&self) -> u16 {
        if self.show_top_bar {
            1
        } else {
            0
        }
    }

    fn viewport_rows(&self, total_rows: u16) -> u16 {
        total_rows.saturating_sub(1 + self.row_offset()).max(1)
    }

    fn active_url(&self) -> &str {
        self.tabs
            .active()
            .map(|t| t.url.as_str())
            .unwrap_or(&self.initial_url)
    }

    fn active_title(&self) -> &str {
        self.tabs.active().map(|t| t.title.as_str()).unwrap_or("")
    }

    fn active_loading(&self) -> bool {
        self.tabs.active().map(|t| t.loading).unwrap_or(true)
    }
}

pub fn run(args: CliArgs) -> Result<(), String> {
    tty::install_signal_handlers();
    let chrome_bin = chrome::discover_chrome(args.chrome.as_deref())?;
    let profile_dir = profile::default_profile_dir()?;
    let _profile_guard = profile::prepare_profile(&profile_dir)?;

    let mut raw_tty = RawTty::enter()?;
    let (caps, mut temp_dir) = graphics::probe_terminal_caps()?;
    let mut term_size = TermSize::query()?;
    let cached_cell_px = term_size.cell_px();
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
            }),
        );
    }
    raw_tty
        .enter_alt_screen()
        .map_err(|e| format!("failed to enter alt screen: {e}"))?;

    let (mut chrome, cdp_reader) = ChromeProcess::spawn(&chrome_bin, &profile_dir, args.scale)?;

    let (tx, rx) = mpsc::channel::<AppEvent>();
    spawn_cdp_reader(cdp_reader, tx.clone());
    spawn_input_reader(tx.clone());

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

    let force_whole = args.whole_frame || caps.force_whole_frame;
    let mut layers = Layers::new();
    let mut window_tracker = WindowTracker::new(cfg!(target_os = "macos"));
    let mut state = AppState::new(!args.no_top_bar, &args.url);

    let version_id = chrome.send("Browser.getVersion", json!({}), None)?;
    chrome.send(
        "Target.setDiscoverTargets",
        json!({ "discover": true }),
        None,
    )?;
    let get_targets_id = chrome.send("Target.getTargets", json!({}), None)?;

    let mut last_activity = Instant::now();
    let mut last_ack = Instant::now() - Duration::from_secs(1);
    let mut last_resize_poll = Instant::now();
    let mut last_spinner = Instant::now();
    let mut last_scroll_y: Option<i32> = None;
    let mut focused = true;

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

        let mut newest_frame: Option<(String, Option<i32>)> = None;
        let mut extra_out = Vec::new();
        let mut last_mouse_move: Option<MouseEvent> = None;
        let mut wheel_delta: i32 = 0;

        for ev in batch {
            match ev {
                AppEvent::Term(tev) => {
                    last_activity = Instant::now();
                    match tev {
                        TermEvent::Focus(f) => focused = f,
                        TermEvent::ClipboardRead(text) => {
                            if let Some((new_tab, _)) = state.pending_clip_open.take() {
                                let url = keymap::normalize_url(&text);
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
                            handle_paste(&mut state, &mut chrome, &text);
                        }
                        TermEvent::Mouse(m) => match m.kind {
                            MouseKind::Move => last_mouse_move = Some(m),
                            MouseKind::WheelUp => wheel_delta -= 120,
                            MouseKind::WheelDown => wheel_delta += 120,
                            _ => {
                                if let Some(sid) = state.tabs.active_session_id() {
                                    dispatch_mouse(
                                        &mut chrome,
                                        sid,
                                        &m,
                                        term_size,
                                        state.row_offset(),
                                    );
                                }
                            }
                        },
                        TermEvent::Key(key) => {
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
                                args.scale,
                                &mut window_tracker,
                                &mut layers,
                                &mut extra_out,
                            );
                        }
                    }
                }
                AppEvent::CdpClosed => {
                    if chrome.watchdog_triggered() {
                        writer.shutdown();
                        return Err("Chrome startup timed out".to_string());
                    }
                    state.quit = true;
                }
                AppEvent::WriterIdle => {}
                AppEvent::Cdp(msg) => {
                    chrome.disarm_watchdog();
                    handle_cdp_message(
                        &mut state,
                        &msg,
                        version_id,
                        get_targets_id,
                        &mut chrome,
                        term_size,
                        args.scale,
                        &mut window_tracker,
                        &mut layers,
                        &mut newest_frame,
                        &mut extra_out,
                    )?;
                }
            }
        }

        if state.quit {
            break;
        }

        if let Some(sid) = state.tabs.active_session_id() {
            if let Some(m) = last_mouse_move {
                dispatch_mouse(&mut chrome, sid, &m, term_size, state.row_offset());
            }
            if wheel_delta != 0 {
                let _ = chrome.send(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseWheel",
                        "x": 100,
                        "y": 100,
                        "deltaX": 0,
                        "deltaY": wheel_delta,
                    }),
                    Some(sid),
                );
            }
        }

        if let Some((new_tab, deadline)) = state.pending_clip_open {
            if Instant::now() >= deadline {
                state.pending_clip_open = None;
                if let Some(yanked) = state.last_yank.clone() {
                    let url = keymap::normalize_url(&yanked);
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
        let row_offset = state.row_offset();
        let vp_rows = state.viewport_rows(term_size.rows);

        if let Some((data_b64, scroll_y)) = newest_frame {
            let scroll_dy_hint = match (last_scroll_y, scroll_y) {
                (Some(prev), Some(curr)) if curr != prev => {
                    Some(((curr - prev) as f64 * args.scale).round() as i32)
                }
                _ => None,
            };
            if scroll_y.is_some() {
                last_scroll_y = scroll_y;
            }
            render_page_frame(
                &data_b64,
                term_size,
                row_offset,
                vp_rows,
                force_whole || state.zoom_pct != 100,
                scroll_dy_hint,
                &mut layers,
                &mut temp_dir,
                &mut frame_buf,
            );
        } else {
            let idle_start = Instant::now();
            let before = frame_buf.len();
            if layers.maybe_idle_flatten(row_offset, &mut temp_dir, &mut frame_buf)
                && crate::trace::is_enabled()
            {
                crate::trace::log(
                    "idle_flatten",
                    json!({
                        "ms": (idle_start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0,
                        "bytes_out": frame_buf.len().saturating_sub(before),
                    }),
                );
            }
        }

        if let Overlay::Picker(ref mut picker) = state.overlay {
            let area = Rect::new(0, 0, term_size.cols, term_size.rows);
            picker.update_preview(area, &mut temp_dir, &mut frame_buf);
        }

        if state.ui_dirty {
            draw_ui(&mut terminal, &state);
            frame_buf.extend_from_slice(&terminal.backend_mut().take_bytes());
            state.ui_dirty = false;
        }

        if !frame_buf.is_empty() {
            writer.submit(frame_buf);
        }

        if let Some(sid) = state.tabs.active_session_id() {
            let ack_interval = if !focused {
                Duration::from_millis(500)
            } else if last_activity.elapsed() <= Duration::from_millis(500) {
                Duration::ZERO
            } else {
                Duration::from_millis(100)
            };
            if !chrome.ack_queue.is_empty() && last_ack.elapsed() >= ack_interval {
                let mut acked = 0usize;
                if ack_interval == Duration::ZERO {
                    while let Ok(true) = chrome.ack_next_screencast(sid) {
                        acked += 1;
                    }
                } else if let Ok(true) = chrome.ack_next_screencast(sid) {
                    acked = 1;
                }
                if acked > 0 && crate::trace::is_enabled() {
                    crate::trace::log(
                        "ack",
                        json!({
                            "count": acked,
                            "interval_ms": ack_interval.as_millis() as u64,
                        }),
                    );
                }
                last_ack = Instant::now();
            }
        }

        if tty::take_resized() || last_resize_poll.elapsed() >= Duration::from_millis(100) {
            last_resize_poll = Instant::now();
            if let Ok(new_size) = TermSize::poll_ioctl(cached_cell_px) {
                if new_size != term_size {
                    term_size = new_size;
                    terminal.backend_mut().resize(
                        term_size.cols,
                        term_size.rows,
                        term_size.width_px,
                        term_size.height_px,
                    );
                    let _ = terminal.autoresize();
                    let mut out = Vec::new();
                    layers.reset(&mut out);
                    state.ui_dirty = true;
                    if !out.is_empty() {
                        writer.submit(out);
                    }
                    if let Some(sid) = state.tabs.active_session_id() {
                        let _ = resize_viewport(
                            &mut chrome,
                            sid,
                            term_size,
                            state.viewport_rows(term_size.rows),
                            args.scale,
                            &mut window_tracker,
                        );
                    }
                }
            }
        }
    }

    chrome.shutdown();
    writer.shutdown();
    crate::trace::flush();
    drop(raw_tty);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_cdp_message(
    state: &mut AppState,
    msg: &Value,
    version_id: u64,
    get_targets_id: u64,
    chrome: &mut ChromeProcess,
    term_size: TermSize,
    scale: f64,
    wt: &mut WindowTracker,
    layers: &mut Layers,
    newest_frame: &mut Option<(String, Option<i32>)>,
    extra_out: &mut Vec<u8>,
) -> Result<(), String> {
    if let Some(id) = msg.get("id").and_then(|v| v.as_u64()) {
        if id == version_id {
            if let Some(ua) = msg.pointer("/result/userAgent").and_then(|v| v.as_str()) {
                state.user_agent = Some(ua.to_string());
                if let Some(sid) = state.tabs.active_session_id() {
                    let _ = chrome.apply_user_agent_override(sid, ua);
                }
            }
            return Ok(());
        }
        if id == get_targets_id {
            if let Some(infos) = msg
                .pointer("/result/targetInfos")
                .and_then(|v| v.as_array())
            {
                let mut found = false;
                for info in infos {
                    if info.get("type").and_then(|v| v.as_str()) == Some("page") {
                        if let Some(tid) = info.get("targetId").and_then(|v| v.as_str()) {
                            if state.tabs.find_by_target(tid).is_none() {
                                let url = info.get("url").and_then(|v| v.as_str()).unwrap_or("");
                                let title =
                                    info.get("title").and_then(|v| v.as_str()).unwrap_or("");
                                state.tabs.add_tab(
                                    tid.to_string(),
                                    url.to_string(),
                                    title.to_string(),
                                    None,
                                    !found,
                                );
                                attach_target(state, chrome, tid)?;
                            }
                            found = true;
                        }
                    }
                }
                if !found {
                    let url = state.initial_url.clone();
                    chrome.send("Target.createTarget", json!({ "url": url }), None)?;
                }
            }
            return Ok(());
        }
        if let Some(tid) = state.pending_attaches.remove(&id) {
            if let Some(sid) = msg.pointer("/result/sessionId").and_then(|v| v.as_str()) {
                state.tabs.set_session(&tid, sid.to_string());
                chrome.send("Page.enable", json!({}), Some(sid))?;
                chrome.install_page_hooks(sid)?;
                if let Some(ref ua) = state.user_agent {
                    let _ = chrome.apply_user_agent_override(sid, ua);
                }
                let is_active = state
                    .tabs
                    .active()
                    .map(|t| t.target_id == tid)
                    .unwrap_or(false);
                if is_active {
                    let vp_rows = state.viewport_rows(term_size.rows);
                    resize_viewport(chrome, sid, term_size, vp_rows, scale, wt)?;
                    if !state.initial_navigated {
                        state.initial_navigated = true;
                        let url = state.initial_url.clone();
                        if let Some(t) = state.tabs.active_mut() {
                            t.url = url.clone();
                        }
                        chrome.send("Page.navigate", json!({ "url": url }), Some(sid))?;
                    }
                }
                state.ui_dirty = true;
            }
            return Ok(());
        }
        if let Some(kind) = state.pending_evals.remove(&id) {
            if let Some(val_str) = msg.pointer("/result/result/value").and_then(|v| v.as_str()) {
                match kind {
                    EvalKind::Title => {
                        if let Some(sid) = msg.get("sessionId").and_then(|v| v.as_str()) {
                            if let Some(idx) = state.tabs.find_by_session(sid) {
                                if !val_str.is_empty() && state.tabs.tabs[idx].title != val_str {
                                    state.tabs.tabs[idx].title = val_str.to_string();
                                    state.ui_dirty = true;
                                }
                            }
                        }
                    }
                    EvalKind::Hints { new_tab, yank } => {
                        let (cw, ch) = term_size.cell_px();
                        let grid = hints::GridMetrics {
                            cell_w: cw,
                            cell_h: ch,
                            row_offset: state.row_offset(),
                            cols: term_size.cols,
                            rows: term_size.rows,
                            scale,
                        };
                        if let Some(sess) = HintSession::from_json(val_str, new_tab, yank, grid) {
                            state.hints = Some(sess);
                            state.mode = Mode::Hints;
                            state.ui_dirty = true;
                        } else {
                            state.set_notice("No clickable elements");
                        }
                    }
                    EvalKind::SnapCursor => {
                        if let Ok(v) = serde_json::from_str::<Value>(val_str) {
                            if let (Some(x), Some(y)) = (
                                v.get("x").and_then(|n| n.as_i64()),
                                v.get("y").and_then(|n| n.as_i64()),
                            ) {
                                state.cursor.x = x as i32;
                                state.cursor.y = y as i32;
                                let (cw, ch) = term_size.cell_px();
                                state.cursor.encode_show(
                                    cw,
                                    ch,
                                    state.row_offset(),
                                    scale,
                                    extra_out,
                                );
                                state.ui_dirty = true;
                            }
                        }
                    }
                    EvalKind::YankUnderCursor => {
                        if !val_str.is_empty() {
                            emit_osc52(extra_out, val_str);
                            state.last_yank = Some(val_str.to_string());
                            state.set_notice("Copied");
                        }
                    }
                    EvalKind::StuckProbe => {
                        if state.stuck_probe.as_ref().map(|p| p.eval_id) == Some(id) {
                            state.stuck_probe = None;
                        }
                    }
                }
            } else if matches!(kind, EvalKind::StuckProbe)
                && state.stuck_probe.as_ref().map(|p| p.eval_id) == Some(id)
            {
                state.stuck_probe = None;
            }
            return Ok(());
        }
        return Ok(());
    }

    let Some(method) = msg.get("method").and_then(|v| v.as_str()) else {
        return Ok(());
    };
    let msg_sid = msg.get("sessionId").and_then(|v| v.as_str());

    match method {
        "Target.targetCreated" => {
            if let Some(info) = msg.pointer("/params/targetInfo") {
                if info.get("type").and_then(|v| v.as_str()) == Some("page") {
                    if let Some(tid) = info.get("targetId").and_then(|v| v.as_str()) {
                        if state.tabs.find_by_target(tid).is_none() {
                            let url = info.get("url").and_then(|v| v.as_str()).unwrap_or("");
                            let title = info.get("title").and_then(|v| v.as_str()).unwrap_or("");
                            let opener = info
                                .get("openerId")
                                .and_then(|v| v.as_str())
                                .map(str::to_string);
                            // Stop previous active tab's screencast before switching.
                            if let Some((rgb, w, h)) = layers.prev_frame() {
                                state.tabs.update_active_thumbnail(rgb, w, h);
                            }
                            if let Some(old_sid) = state.tabs.active_session_id() {
                                let _ =
                                    chrome.send("Page.stopScreencast", json!({}), Some(old_sid));
                            }
                            state.tabs.add_tab(
                                tid.to_string(),
                                url.to_string(),
                                title.to_string(),
                                opener,
                                true,
                            );
                            layers.reset(extra_out);
                            attach_target(state, chrome, tid)?;
                            state.ui_dirty = true;
                        }
                    }
                }
            }
        }
        "Target.targetInfoChanged" => {
            if let Some(info) = msg.pointer("/params/targetInfo") {
                if let Some(tid) = info.get("targetId").and_then(|v| v.as_str()) {
                    if let Some(idx) = state.tabs.find_by_target(tid) {
                        if let Some(t) = info.get("title").and_then(|v| v.as_str()) {
                            if !t.is_empty() && state.tabs.tabs[idx].title != t {
                                state.tabs.tabs[idx].title = t.to_string();
                                state.ui_dirty = true;
                            }
                        }
                        if let Some(u) = info.get("url").and_then(|v| v.as_str()) {
                            if !u.is_empty() && state.tabs.tabs[idx].url != u {
                                state.tabs.tabs[idx].url = u.to_string();
                                state.ui_dirty = true;
                            }
                        }
                    }
                }
            }
        }
        "Target.targetDestroyed" => {
            if let Some(tid) = msg.pointer("/params/targetId").and_then(|v| v.as_str()) {
                if let Some(idx) = state.tabs.find_by_target(tid) {
                    let was_active = idx == state.tabs.active_idx;
                    state.tabs.remove_tab(idx);
                    if state.tabs.is_empty() {
                        state.quit = true;
                    } else if was_active {
                        activate_current_tab_screencast(
                            state, chrome, term_size, scale, wt, layers, extra_out,
                        );
                    }
                    state.ui_dirty = true;
                }
            }
        }
        "Page.screencastFrame" => {
            if msg_sid == state.tabs.active_session_id() {
                if let Some(frame_id) = msg.pointer("/params/sessionId").and_then(|v| v.as_i64()) {
                    chrome.ack_queue.push_back(frame_id);
                }
                if let Some(ref hs) = state.hints {
                    let sx = msg
                        .pointer("/params/metadata/scrollOffsetX")
                        .and_then(|v| v.as_f64())
                        .map(|v| v.round() as i32)
                        .unwrap_or(hs.scroll_x);
                    let sy = msg
                        .pointer("/params/metadata/scrollOffsetY")
                        .and_then(|v| v.as_f64())
                        .map(|v| v.round() as i32)
                        .unwrap_or(hs.scroll_y);
                    if (sx - hs.scroll_x).abs() > 2 || (sy - hs.scroll_y).abs() > 2 {
                        state.hints = None;
                        state.mode = Mode::Normal;
                        state.ui_dirty = true;
                    }
                }
                if let Some(data_b64) = msg.pointer("/params/data").and_then(|v| v.as_str()) {
                    let sy = msg
                        .pointer("/params/metadata/scrollOffsetY")
                        .and_then(|v| v.as_f64())
                        .map(|v| v.round() as i32);
                    if crate::trace::is_enabled() {
                        crate::trace::log(
                            "cdp_frame",
                            json!({
                                "frame_id": msg.pointer("/params/sessionId").and_then(|v| v.as_i64()),
                                "b64_len": data_b64.len(),
                                "scroll_y": sy,
                                "dev_w": msg.pointer("/params/metadata/deviceWidth").and_then(|v| v.as_f64()),
                                "dev_h": msg.pointer("/params/metadata/deviceHeight").and_then(|v| v.as_f64()),
                            }),
                        );
                    }
                    *newest_frame = Some((data_b64.to_string(), sy));
                }
            } else if let Some(sid) = msg_sid {
                // Always ack stale frames from background tabs so Chrome doesn't stall.
                if let Some(frame_id) = msg.pointer("/params/sessionId").and_then(|v| v.as_i64()) {
                    let _ = chrome.send(
                        "Page.screencastFrameAck",
                        json!({ "sessionId": frame_id }),
                        Some(sid),
                    );
                }
            }
        }
        "Page.frameNavigated" => {
            if msg.pointer("/params/frame/parentId").is_none() {
                if let (Some(sid), Some(u)) = (
                    msg_sid,
                    msg.pointer("/params/frame/url").and_then(|v| v.as_str()),
                ) {
                    if let Some(idx) = state.tabs.find_by_session(sid) {
                        state.tabs.tabs[idx].url = u.to_string();
                        state.ui_dirty = true;
                    }
                }
            }
        }
        "Page.loadEventFired" | "Page.frameStoppedLoading" => {
            if crate::trace::is_enabled() {
                crate::trace::log(
                    "cdp_load",
                    json!({ "method": method, "session_id": msg_sid }),
                );
            }
            if let Some(sid) = msg_sid {
                if let Some(idx) = state.tabs.find_by_session(sid) {
                    state.tabs.tabs[idx].loading = false;
                    state.ui_dirty = true;
                }
                if let Ok(eid) = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": "document.title", "returnByValue": true }),
                    Some(sid),
                ) {
                    state.pending_evals.insert(eid, EvalKind::Title);
                }
            }
        }
        "Page.javascriptDialogOpening" => {
            let kind = msg
                .pointer("/params/type")
                .and_then(|v| v.as_str())
                .unwrap_or("alert")
                .to_string();
            let message = msg
                .pointer("/params/message")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let default_prompt = msg
                .pointer("/params/defaultPrompt")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            state.overlay = Overlay::Dialog(DialogState::new(kind, message, default_prompt));
            state.ui_dirty = true;
        }
        "Page.fileChooserOpened" => {
            state.set_notice("File chooser blocked");
        }
        "Runtime.bindingCalled" => {
            let name = msg
                .pointer("/params/name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let payload = msg
                .pointer("/params/payload")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if name == "__chrominal_copy" && !payload.is_empty() {
                emit_osc52(extra_out, payload);
                state.last_yank = Some(payload.to_string());
                state.set_notice("Copied");
            } else if name == "__chrominal_notice" && !payload.is_empty() {
                state.set_notice(payload);
            } else if name == "__chrominal_focus" && state.mode != Mode::Browser {
                let editable = payload == "1";
                if editable && state.mode == Mode::Normal {
                    state.mode = Mode::Insert;
                    state.ui_dirty = true;
                } else if !editable && state.mode == Mode::Insert {
                    state.mode = Mode::Normal;
                    state.ui_dirty = true;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn attach_target(
    state: &mut AppState,
    chrome: &mut ChromeProcess,
    target_id: &str,
) -> Result<(), String> {
    if state.pending_attaches.values().any(|t| t == target_id) {
        return Ok(());
    }
    let id = chrome.send(
        "Target.attachToTarget",
        json!({ "targetId": target_id, "flatten": true }),
        None,
    )?;
    state.pending_attaches.insert(id, target_id.to_string());
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn switch_to_tab(
    state: &mut AppState,
    new_idx: usize,
    chrome: &mut ChromeProcess,
    term_size: TermSize,
    scale: f64,
    wt: &mut WindowTracker,
    layers: &mut Layers,
    extra_out: &mut Vec<u8>,
) {
    if new_idx >= state.tabs.len() || new_idx == state.tabs.active_idx {
        return;
    }
    if let Some((rgb, w, h)) = layers.prev_frame() {
        state.tabs.update_active_thumbnail(rgb, w, h);
    }
    if let Some(old_sid) = state.tabs.active_session_id() {
        let _ = chrome.send("Page.stopScreencast", json!({}), Some(old_sid));
    }
    state.tabs.activate(new_idx);
    activate_current_tab_screencast(state, chrome, term_size, scale, wt, layers, extra_out);
}

fn activate_current_tab_screencast(
    state: &mut AppState,
    chrome: &mut ChromeProcess,
    term_size: TermSize,
    scale: f64,
    wt: &mut WindowTracker,
    layers: &mut Layers,
    extra_out: &mut Vec<u8>,
) {
    layers.reset(extra_out);
    chrome.ack_queue.clear();
    if let Some(tab) = state.tabs.active() {
        let _ = chrome.send(
            "Target.activateTarget",
            json!({ "targetId": tab.target_id }),
            None,
        );
        if let Some(sid) = tab.session_id.as_deref() {
            let vp_rows = state.viewport_rows(term_size.rows);
            let _ = resize_viewport(chrome, sid, term_size, vp_rows, scale, wt);
        }
    }
    state.ui_dirty = true;
}

fn open_tab_picker(state: &mut AppState) {
    let mru = state.tabs.mru_order();
    let items: Vec<PickerItem<String>> = mru
        .into_iter()
        .map(|i| {
            let t = &state.tabs.tabs[i];
            let title = if t.title.is_empty() {
                t.url.clone()
            } else {
                t.title.clone()
            };
            PickerItem {
                id: t.target_id.clone(),
                title,
                subtitle: t.url.clone(),
                active_marker: i == state.tabs.active_idx,
                thumbnail: t.thumbnail.clone(),
            }
        })
        .collect();
    state.overlay = Overlay::Picker(PickerState::new("Tabs", items));
    state.ui_dirty = true;
}

fn spawn_cdp_reader(mut cdp_reader: std::fs::File, tx: mpsc::Sender<AppEvent>) {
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

fn spawn_input_reader(tx: mpsc::Sender<AppEvent>) {
    thread::spawn(move || {
        let mut parser = InputParser::new();
        let mut buf = [0u8; 256];
        loop {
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
fn handle_key(
    state: &mut AppState,
    key: &KeyEvent,
    chrome: &mut ChromeProcess,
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
            if (key.code == KeyCode::Esc && key.mods.shift)
                || (key.code == KeyCode::Char(']') && key.mods.ctrl)
            {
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
            if let Some(sid) = state.tabs.active_session_id() {
                let _ = chrome.dispatch_key_event(sid, key);
            }
        }
        Mode::Hints => {
            handle_hints_key(state, key, chrome, extra_out);
        }
        Mode::Visual => {
            handle_visual_key(state, key, chrome, term_size, scale, extra_out);
        }
        Mode::Normal => {
            let action = state.keymap.handle_key(key);
            state.ui_dirty = true;
            dispatch_action(
                state, action, chrome, term_size, scale, wt, layers, extra_out,
            );
        }
    }
}

fn handle_hints_key(
    state: &mut AppState,
    key: &KeyEvent,
    chrome: &mut ChromeProcess,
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
                } else if let Some(sid) = state.tabs.active_session_id() {
                    let button = if new_tab { "middle" } else { "left" };
                    click_at(chrome, sid, target.x, target.y, button);
                }
            }
        }
        _ => {}
    }
}

fn handle_visual_key(
    state: &mut AppState,
    key: &KeyEvent,
    chrome: &mut ChromeProcess,
    term_size: TermSize,
    scale: f64,
    extra_out: &mut Vec<u8>,
) {
    state.ui_dirty = true;
    let (cw, ch) = term_size.cell_px();
    let max_x = ((term_size.width_px as f64) / scale).round() as i32;
    let max_y =
        (((state.viewport_rows(term_size.rows) as u32 * ch as u32) as f64) / scale).round() as i32;
    let step_x = ((cw as f64) / scale).round().max(4.0) as i32;
    let step_y = ((ch as f64) / scale).round().max(4.0) as i32;
    let sid = state.tabs.active_session_id().map(str::to_string);

    let mut moved = false;
    match (&key.code, key.mods.ctrl) {
        (KeyCode::Esc, _) => {
            if state.cursor.dragging {
                if let Some(ref s) = sid {
                    let _ = chrome.send(
                        "Input.dispatchMouseEvent",
                        json!({ "type": "mouseReleased", "x": state.cursor.x, "y": state.cursor.y, "button": "left", "clickCount": 1 }),
                        Some(s),
                    );
                }
            }
            state.cursor.encode_hide(extra_out);
            state.mode = Mode::Normal;
            return;
        }
        (KeyCode::Char('h'), false) => {
            state.cursor.move_by(-step_x, 0, max_x, max_y);
            moved = true;
        }
        (KeyCode::Char('l'), false) => {
            state.cursor.move_by(step_x, 0, max_x, max_y);
            moved = true;
        }
        (KeyCode::Char('k'), false) => {
            state.cursor.move_by(0, -step_y, max_x, max_y);
            moved = true;
        }
        (KeyCode::Char('j'), false) => {
            state.cursor.move_by(0, step_y, max_x, max_y);
            moved = true;
        }
        (KeyCode::Char('H'), false) => {
            state.cursor.move_by(-step_x * 5, 0, max_x, max_y);
            moved = true;
        }
        (KeyCode::Char('L'), false) => {
            state.cursor.move_by(step_x * 5, 0, max_x, max_y);
            moved = true;
        }
        (KeyCode::Char('K'), false) => {
            state.cursor.move_by(0, -step_y * 5, max_x, max_y);
            moved = true;
        }
        (KeyCode::Char('J'), false) => {
            state.cursor.move_by(0, step_y * 5, max_x, max_y);
            moved = true;
        }
        (KeyCode::Char('h'), true) => {
            state.cursor.move_by(-4, 0, max_x, max_y);
            moved = true;
        }
        (KeyCode::Char('l'), true) => {
            state.cursor.move_by(4, 0, max_x, max_y);
            moved = true;
        }
        (KeyCode::Char('k'), true) => {
            state.cursor.move_by(0, -4, max_x, max_y);
            moved = true;
        }
        (KeyCode::Char('j'), true) => {
            state.cursor.move_by(0, 4, max_x, max_y);
            moved = true;
        }
        (KeyCode::Enter, _) | (KeyCode::Char(' '), false) | (KeyCode::Char('c'), false) => {
            if let Some(ref s) = sid {
                click_at(chrome, s, state.cursor.x, state.cursor.y, "left");
            }
        }
        (KeyCode::Char('m'), false) => {
            if let Some(ref s) = sid {
                click_at(chrome, s, state.cursor.x, state.cursor.y, "middle");
            }
        }
        (KeyCode::Char('R'), false) => {
            if let Some(ref s) = sid {
                click_at(chrome, s, state.cursor.x, state.cursor.y, "right");
            }
        }
        (KeyCode::Char('i'), false) => {
            if let Some(ref s) = sid {
                click_at(chrome, s, state.cursor.x, state.cursor.y, "left");
            }
            state.cursor.encode_hide(extra_out);
            state.mode = Mode::Insert;
            return;
        }
        (KeyCode::Char('s'), false) => {
            state.cursor.dragging = !state.cursor.dragging;
            if let Some(ref s) = sid {
                let kind = if state.cursor.dragging {
                    "mousePressed"
                } else {
                    "mouseReleased"
                };
                let _ = chrome.send(
                    "Input.dispatchMouseEvent",
                    json!({ "type": kind, "x": state.cursor.x, "y": state.cursor.y, "button": "left", "clickCount": 1 }),
                    Some(s),
                );
            }
        }
        (KeyCode::Char('y'), false) => {
            if let Some(ref s) = sid {
                let expr = format!(
                    "(() => {{ const sel = String(window.getSelection() || ''); if (sel) return sel; const el = document.elementFromPoint({}, {}); return el ? (el.href || el.innerText || '') : ''; }})()",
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
        (KeyCode::Char('e'), false) | (KeyCode::Tab, false) => {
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
            .encode_place(cw, ch, state.row_offset(), scale, extra_out);
        if state.cursor.should_send_hover() {
            if let Some(ref s) = sid {
                let buttons = if state.cursor.dragging { 1 } else { 0 };
                let _ = chrome.send(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseMoved",
                        "x": state.cursor.x,
                        "y": state.cursor.y,
                        "buttons": buttons,
                    }),
                    Some(s),
                );
            }
        }
    }
}

fn click_at(chrome: &mut ChromeProcess, sid: &str, x: i32, y: i32, button: &str) {
    let _ = chrome.send(
        "Input.dispatchMouseEvent",
        json!({ "type": "mousePressed", "x": x, "y": y, "button": button, "clickCount": 1 }),
        Some(sid),
    );
    let _ = chrome.send(
        "Input.dispatchMouseEvent",
        json!({ "type": "mouseReleased", "x": x, "y": y, "button": button, "clickCount": 1 }),
        Some(sid),
    );
}

#[allow(clippy::too_many_arguments)]
fn handle_picker_key(
    state: &mut AppState,
    key: &KeyEvent,
    chrome: &mut ChromeProcess,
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
            state.overlay = Overlay::None;
        }
        (KeyCode::Enter, _) => {
            let target_id = if let Overlay::Picker(ref mut p) = state.overlay {
                let id = p.selected_item().map(|i| i.id.clone());
                p.cleanup_previews(extra_out);
                id
            } else {
                None
            };
            state.overlay = Overlay::None;
            if let Some(tid) = target_id {
                if let Some(idx) = state.tabs.find_by_target(&tid) {
                    switch_to_tab(state, idx, chrome, term_size, scale, wt, layers, extra_out);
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
            let removed_id = if let Overlay::Picker(ref mut p) = state.overlay {
                p.cleanup_previews(extra_out);
                p.remove_selected().map(|i| i.id)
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
        (KeyCode::Backspace, _) => {
            if let Overlay::Picker(ref mut p) = state.overlay {
                p.backspace();
            }
        }
        (KeyCode::Char(ch), false) if !key.mods.alt => {
            if let Overlay::Picker(ref mut p) = state.overlay {
                p.push_char(*ch);
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_prompt_key(
    state: &mut AppState,
    key: &KeyEvent,
    chrome: &mut ChromeProcess,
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
fn submit_prompt(
    state: &mut AppState,
    kind: PromptKind,
    text: &str,
    chrome: &mut ChromeProcess,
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
                "topbar" => {
                    state.show_top_bar = !state.show_top_bar;
                    layers.reset(extra_out);
                    if let Some(ref s) = sid {
                        let _ = resize_viewport(
                            chrome,
                            s,
                            term_size,
                            state.viewport_rows(term_size.rows),
                            scale,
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

#[allow(clippy::too_many_arguments)]
fn dispatch_action(
    state: &mut AppState,
    action: Action,
    chrome: &mut ChromeProcess,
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
            if let Some(ref s) = sid {
                let _ = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": format!("window.scrollBy({dx}, {dy})") }),
                    Some(s),
                );
            }
        }
        Action::ScrollHalfPage { down } => {
            if let Some(ref s) = sid {
                let half = (term_size.height_px as i32 / 2).max(100);
                let dy = if down { half } else { -half };
                let _ = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": format!("window.scrollBy(0, {dy})") }),
                    Some(s),
                );
            }
        }
        Action::ScrollTop => {
            if let Some(ref s) = sid {
                let _ = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": "window.scrollTo(0, 0)" }),
                    Some(s),
                );
            }
        }
        Action::ScrollBottom => {
            if let Some(ref s) = sid {
                let _ = chrome.send(
                    "Runtime.evaluate",
                    json!({ "expression": "window.scrollTo(0, document.documentElement.scrollHeight)" }),
                    Some(s),
                );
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
        Action::OpenPrompt(kind) => {
            state.overlay = Overlay::Prompt(PromptState::new(kind, ""));
        }
        Action::NewTabPrompt => {
            state.overlay = Overlay::Prompt(PromptState::new(PromptKind::OpenNewTab, ""));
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
        Action::OpenClipboard { new_tab } => {
            extra_out.extend_from_slice(b"\x1b]52;c;?\x1b\\");
            state.pending_clip_open = Some((new_tab, Instant::now() + Duration::from_millis(250)));
        }
        Action::EnterInsert => state.mode = Mode::Insert,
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
        Action::EnterVisual => {
            state.mode = Mode::Visual;
            let (cw, ch) = term_size.cell_px();
            state
                .cursor
                .encode_show(cw, ch, state.row_offset(), scale, extra_out);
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

fn handle_paste(state: &mut AppState, chrome: &mut ChromeProcess, text: &str) {
    if let Overlay::Prompt(ref mut prompt) = state.overlay {
        prompt.insert_str(text);
        state.ui_dirty = true;
        return;
    }
    if matches!(state.mode, Mode::Insert | Mode::Browser) {
        if let Some(sid) = state.tabs.active_session_id() {
            let _ = chrome.send("Input.insertText", json!({ "text": text }), Some(sid));
        }
    }
}

fn navigate_url(chrome: &mut ChromeProcess, session_id: Option<&str>, url: &str, new_tab: bool) {
    if new_tab {
        let _ = chrome.send("Target.createTarget", json!({ "url": url }), None);
    } else if let Some(sid) = session_id {
        let _ = chrome.send("Page.navigate", json!({ "url": url }), Some(sid));
    }
}

fn run_window_find(
    chrome: &mut ChromeProcess,
    session_id: Option<&str>,
    query: &str,
    backward: bool,
) {
    if let Some(sid) = session_id {
        let escaped = serde_json::to_string(query).unwrap_or_else(|_| "\"\"".to_string());
        let expr = format!("window.find({escaped}, false, {backward}, true)");
        let _ = chrome.send("Runtime.evaluate", json!({ "expression": expr }), Some(sid));
    }
}

fn emit_osc52(out: &mut Vec<u8>, text: &str) {
    let b64 = base64::encode(text.as_bytes());
    out.extend_from_slice(format!("\x1b]52;c;{b64}\x1b\\").as_bytes());
}

fn dispatch_mouse(
    chrome: &mut ChromeProcess,
    sid: &str,
    m: &MouseEvent,
    term_size: TermSize,
    row_offset: u16,
) {
    let (cw, ch) = term_size.cell_px();
    let x = (m.x.saturating_sub(1) as i32) * (cw as i32);
    let y = (m.y.saturating_sub(1 + row_offset) as i32).max(0) * (ch as i32);
    let (kind, button, click_count) = match m.kind {
        MouseKind::Down(b) => ("mousePressed", mouse_button(b), 1),
        MouseKind::Up(b) => ("mouseReleased", mouse_button(b), 1),
        MouseKind::Move => ("mouseMoved", "none", 0),
        _ => return,
    };
    let _ = chrome.send(
        "Input.dispatchMouseEvent",
        json!({
            "type": kind,
            "x": x,
            "y": y,
            "button": button,
            "clickCount": click_count,
        }),
        Some(sid),
    );
}

fn mouse_button(b: u8) -> &'static str {
    match b {
        1 => "middle",
        2 => "right",
        _ => "left",
    }
}

fn draw_ui(terminal: &mut Terminal<AnsiBackend>, state: &AppState) {
    let prompt_ref = match &state.overlay {
        Overlay::Prompt(p) => Some(p),
        _ => None,
    };
    let right_info = if let Some((ref msg, _)) = state.status_notice {
        msg.clone()
    } else if state.mode == Mode::Visual {
        if state.cursor.dragging {
            format!("({}, {}) DRAG", state.cursor.x, state.cursor.y)
        } else {
            format!("({}, {})", state.cursor.x, state.cursor.y)
        }
    } else {
        format!("{}%", state.scroll_pct)
    };
    let pending = state.keymap.pending_display();

    let _ = terminal.draw(|frame| {
        let area = frame.area();
        let top_h = if state.show_top_bar { 1 } else { 0 };
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(top_h),
                Constraint::Min(0),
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

        bars::render_bottom_bar(
            frame,
            chunks[2],
            &BottomBarInfo {
                mode: state.mode,
                pending_keys: &pending,
                prompt: prompt_ref,
                right_info: &right_info,
            },
        );

        if let Some(ref hs) = state.hints {
            hints::render_hints(frame, area, hs);
        }

        if let Overlay::Picker(ref picker) = state.overlay {
            picker.render(frame, area);
        } else if let Overlay::Dialog(ref dlg) = state.overlay {
            dialog::render_dialog(frame, area, dlg);
        } else if matches!(state.overlay, Overlay::Help) {
            dialog::render_help(frame, area);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn render_page_frame(
    data_b64: &str,
    term_size: TermSize,
    row_offset: u16,
    vp_rows: u16,
    force_whole: bool,
    scroll_dy_hint: Option<i32>,
    layers: &mut Layers,
    temp_dir: &mut Option<TempFrameDir>,
    out: &mut Vec<u8>,
) {
    let t0 = Instant::now();
    let before_out = out.len();
    let Ok(png_bytes) = base64::decode(data_b64) else {
        return;
    };
    let t_b64 = t0.elapsed();
    if force_whole {
        out.extend_from_slice(&graphics::encode_whole_png_frame(
            &png_bytes,
            1,
            1,
            CellRect {
                col: 0,
                row: row_offset,
                cols: term_size.cols,
                rows: vp_rows,
            },
        ));
        if crate::trace::is_enabled() {
            crate::trace::log(
                "frame_render",
                json!({
                    "b64_len": data_b64.len(),
                    "png_len": png_bytes.len(),
                    "b64_ms": ms_f64(t_b64),
                    "decode_ms": 0.0,
                    "layers_ms": ms_f64(t0.elapsed() - t_b64),
                    "total_ms": ms_f64(t0.elapsed()),
                    "mode": "whole_png",
                    "strips": 0,
                    "placed_count": 1,
                    "bytes_out": out.len().saturating_sub(before_out),
                }),
            );
        }
        return;
    }
    let t_dec0 = Instant::now();
    if let Ok((w, h, rgb)) = graphics::decode_png_rgb(&png_bytes) {
        let t_dec = t_dec0.elapsed();
        let (cw, cropped) =
            WindowTracker::crop_rgb_if_clamped(rgb, w, h, term_size.width_px as u32);
        let (cell_w, cell_h) = term_size.cell_px();
        let t_lay0 = Instant::now();
        let stats = layers.update(
            &FrameView {
                rgb: &cropped,
                png_bytes: Some(&png_bytes),
                w: cw,
                h,
                cell_w,
                cell_h,
                row_offset,
                force_whole: false,
                scroll_dy_hint,
            },
            temp_dir,
            out,
        );
        let t_lay = t_lay0.elapsed();
        if crate::trace::is_enabled() {
            crate::trace::log(
                "frame_render",
                json!({
                    "b64_len": data_b64.len(),
                    "png_len": png_bytes.len(),
                    "b64_ms": ms_f64(t_b64),
                    "decode_ms": ms_f64(t_dec),
                    "layers_ms": ms_f64(t_lay),
                    "total_ms": ms_f64(t0.elapsed()),
                    "w": cw,
                    "h": h,
                    "scroll_dy_hint": scroll_dy_hint,
                    "mode": stats.mode,
                    "strips": stats.strips,
                    "placed_count": stats.placed_count,
                    "bytes_out": out.len().saturating_sub(before_out),
                }),
            );
        }
    }
}

fn ms_f64(d: Duration) -> f64 {
    (d.as_secs_f64() * 1000.0 * 100.0).round() / 100.0
}

fn resize_viewport(
    chrome: &mut ChromeProcess,
    sid: &str,
    term_size: TermSize,
    vp_rows: u16,
    scale: f64,
    wt: &mut WindowTracker,
) -> Result<(), String> {
    resize_viewport_zoomed(chrome, sid, term_size, vp_rows, scale, 100, wt)
}

fn resize_viewport_zoomed(
    chrome: &mut ChromeProcess,
    sid: &str,
    term_size: TermSize,
    vp_rows: u16,
    scale: f64,
    zoom_pct: u16,
    wt: &mut WindowTracker,
) -> Result<(), String> {
    let (_, cell_h) = term_size.cell_px();
    let vp_height_px = (vp_rows as u32) * (cell_h as u32);
    let (css_w, css_h) = zoomed_css_dims(term_size.width_px, vp_height_px, scale, zoom_pct);
    let _ = wt.desired_window_bounds((css_w, css_h));
    chrome.send(
        "Emulation.setDeviceMetricsOverride",
        json!({
            "width": css_w,
            "height": css_h,
            "deviceScaleFactor": scale,
            "mobile": false,
        }),
        Some(sid),
    )?;
    chrome.send(
        "Page.startScreencast",
        json!({
            "format": "png",
            "maxWidth": term_size.width_px as u32,
            "maxHeight": vp_height_px,
            "everyNthFrame": 1,
        }),
        Some(sid),
    )?;
    Ok(())
}

fn handle_dialog_key(state: &mut AppState, key: &KeyEvent, chrome: &mut ChromeProcess) {
    state.ui_dirty = true;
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

fn send_stuck_probe(state: &mut AppState, chrome: &mut ChromeProcess) {
    if state.stuck_probe.is_some() {
        return;
    }
    if let Some(sid) = state.tabs.active_session_id().map(str::to_string) {
        if let Ok(eid) = chrome.send("Runtime.evaluate", json!({ "expression": "0" }), Some(&sid)) {
            state.pending_evals.insert(eid, EvalKind::StuckProbe);
            state.stuck_probe = Some(StuckProbe {
                eval_id: eid,
                sent_at: Instant::now(),
                session_id: sid,
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_zoom(
    state: &mut AppState,
    new_zoom: u16,
    chrome: &mut ChromeProcess,
    term_size: TermSize,
    scale: f64,
    wt: &mut WindowTracker,
    layers: &mut Layers,
    extra_out: &mut Vec<u8>,
) {
    if state.zoom_pct == new_zoom {
        return;
    }
    state.zoom_pct = new_zoom;
    layers.reset(extra_out);
    if let Some(sid) = state.tabs.active_session_id() {
        let _ = resize_viewport_zoomed(
            chrome,
            sid,
            term_size,
            state.viewport_rows(term_size.rows),
            scale,
            new_zoom,
            wt,
        );
    }
    state.ui_dirty = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_steps_and_divides_viewport() {
        assert_eq!(step_zoom(100, 1), 110);
        assert_eq!(step_zoom(100, -1), 90);
        assert_eq!(step_zoom(200, 1), 200);
        assert_eq!(step_zoom(50, -1), 50);

        let (w, h) = zoomed_css_dims(800, 600, 1.0, 200);
        assert_eq!((w, h), (400, 300));
    }

    #[test]
    fn stuck_probe_times_out_after_5s() {
        let now = Instant::now();
        let probe = StuckProbe {
            eval_id: 1,
            sent_at: now - Duration::from_secs(6),
            session_id: "S1".into(),
        };
        assert!(probe.is_timed_out(now));
    }
}
