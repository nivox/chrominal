use std::collections::{HashMap, VecDeque};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Condvar, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::Terminal;
use serde_json::{json, Value};

use crate::base64;
use crate::cli::{self, CliArgs, ClickBehavior, RenderScale, ScreencastFormat};
use crate::engine::cdp::{self, FrameDecoder};
use crate::engine::chrome::{self, WindowTracker};
use crate::engine::host::ChromeClient;
use crate::hints::{self, HintSession};
use crate::input::keymap::{self, Action, NormalKeymap};
use crate::input::mode::{Mode, Overlay, PickerPayload};
use crate::profile;
use crate::tabs::TabManager;
use crate::term::cursor::VisualCursor;
use crate::term::graphics::{self, CellRect, LocalTransfer};
use crate::term::input::{
    InputParser, KeyCode, KeyEvent, Modifiers, MouseEvent, MouseKind, TermEvent,
};
use crate::term::layers::{FrameView, Layers};
use crate::term::size::TermSize;
use crate::term::tty::{self, RawTty, WriterThread};
use crate::ui::backend::AnsiBackend;
use crate::ui::bars::{self, BottomBarInfo, TopBarInfo};
use crate::ui::context_menu::{ContextMenuAction, ContextMenuState};
use crate::ui::dialog::{self, DialogState};
use crate::ui::picker::{PickerItem, PickerState};
use crate::ui::prompt::{PromptKind, PromptState};
use crate::ui::reader::{self, ExtractedArticle, ReaderState};

const ZOOM_LEVELS: &[u16] = &[50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200];
const DOUBLE_CLICK_MAX_INTERVAL: Duration = Duration::from_millis(500);
const DOUBLE_CLICK_MAX_DIST_CSS: i32 = 5;

#[derive(Default)]
struct ClickTracker {
    last_button: Option<u8>,
    last_pos: (i32, i32),
    last_down_at: Option<Instant>,
    count: u8,
}

impl ClickTracker {
    fn on_down(&mut self, button: u8, x: i32, y: i32, now: Instant) -> u8 {
        let within_time = self
            .last_down_at
            .is_some_and(|t| now.saturating_duration_since(t) <= DOUBLE_CLICK_MAX_INTERVAL);
        let within_dist = (x - self.last_pos.0).abs() <= DOUBLE_CLICK_MAX_DIST_CSS
            && (y - self.last_pos.1).abs() <= DOUBLE_CLICK_MAX_DIST_CSS;
        if self.last_button == Some(button) && within_time && within_dist {
            self.count = if self.count >= 3 { 1 } else { self.count + 1 };
        } else {
            self.count = 1;
        }
        self.last_button = Some(button);
        self.last_pos = (x, y);
        self.last_down_at = Some(now);
        self.count
    }

    fn on_up(&self, button: u8) -> u8 {
        if self.last_button == Some(button) {
            self.count.max(1)
        } else {
            1
        }
    }

    fn reset(&mut self) {
        self.last_button = None;
        self.last_down_at = None;
        self.count = 0;
    }
}

pub fn step_zoom(current: u16, delta: i32) -> u16 {
    let idx = ZOOM_LEVELS.iter().position(|&z| z >= current).unwrap_or(5);
    let next = (idx as i32 + delta).clamp(0, (ZOOM_LEVELS.len() - 1) as i32) as usize;
    ZOOM_LEVELS[next]
}

pub fn effective_scale(scale: f64, zoom_pct: u16) -> f64 {
    scale * (zoom_pct as f64 / 100.0)
}

pub fn zoomed_css_dims(width_px: u16, vp_height_px: u32, scale: f64, zoom_pct: u16) -> (u32, u32) {
    let factor = effective_scale(scale, zoom_pct);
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
    FrameDecoded(DecodedFrame),
}

struct DecodeRequest {
    gen: u64,
    session_id: String,
    data_b64: String,
    scroll_y: Option<i32>,
    force_whole: bool,
    max_width_px: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveFormat {
    Png,
    Jpeg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScreencastAction {
    RestartScreencast,
    UpdateMetricsAndScreencast,
}

const SUBSTANTIAL_PX: usize = 16_000;
const HEAVY_PNG_BYTES: usize = 500_000;
const BURST_PNG_BYTES: usize = 250_000;
const RENDER_TIER_RATIOS: &[f64] = &[1.0, 0.75, 0.5, 0.375];
const RENDER_TIER_EVERY_NTH: &[u8] = &[1, 1, 2, 3];

struct ScreencastController {
    pref: ScreencastFormat,
    quality: u8,
    render_scale: RenderScale,
    max_fps: u8,
    active: ActiveFormat,
    tier: usize,
    heavy_streak: u8,
    slow_streak: u8,
    fast_streak: u8,
    recent_frames: VecDeque<Instant>,
    last_downgrade: Option<Instant>,
    last_tier_change: Option<Instant>,
    last_frame_at: Instant,
    last_any_change_at: Instant,
    last_ack_sent_at: Option<Instant>,
    last_frame_done_at: Instant,
    chrome_frame_ms_ewma: f64,
    cdp_rtt_ms_ewma: f64,
    last_frame_cost_ms: f64,
}

impl ScreencastController {
    fn new(pref: ScreencastFormat, quality: u8, render_scale: RenderScale, max_fps: u8) -> Self {
        let active = match pref {
            ScreencastFormat::Jpeg => ActiveFormat::Jpeg,
            ScreencastFormat::Auto | ScreencastFormat::Png => ActiveFormat::Png,
        };
        let now = Instant::now();
        Self {
            pref,
            quality,
            render_scale,
            max_fps: max_fps.clamp(1, 60),
            active,
            tier: 0,
            heavy_streak: 0,
            slow_streak: 0,
            fast_streak: 0,
            recent_frames: VecDeque::new(),
            last_downgrade: None,
            last_tier_change: None,
            last_frame_at: now,
            last_any_change_at: now,
            last_ack_sent_at: None,
            last_frame_done_at: now,
            chrome_frame_ms_ewma: 0.0,
            cdp_rtt_ms_ewma: 0.0,
            last_frame_cost_ms: 0.0,
        }
    }

    fn clear_streak(&mut self) {
        self.heavy_streak = 0;
        self.slow_streak = 0;
        self.fast_streak = 0;
        self.recent_frames.clear();
    }

    fn on_reset(&mut self) -> Option<ActiveFormat> {
        self.clear_streak();
        self.last_ack_sent_at = None;
        if self.pref == ScreencastFormat::Auto && self.active == ActiveFormat::Jpeg {
            self.active = ActiveFormat::Png;
            return Some(ActiveFormat::Png);
        }
        None
    }

    fn on_ack_sent(&mut self, now: Instant) {
        self.last_ack_sent_at = Some(now);
    }

    fn on_cdp_frame_arrived(&mut self, now: Instant) {
        if let Some(ack_at) = self.last_ack_sent_at.take() {
            let ms = now.saturating_duration_since(ack_at).as_secs_f64() * 1000.0;
            // Ignore long idle gaps where Chrome simply had nothing to paint.
            if ms <= 1000.0 {
                self.chrome_frame_ms_ewma = if self.chrome_frame_ms_ewma == 0.0 {
                    ms
                } else {
                    self.chrome_frame_ms_ewma * 0.7 + ms * 0.3
                };
            }
        }
    }

    fn on_cdp_rtt(&mut self, rtt_ms: f64) {
        if rtt_ms.is_finite() && (0.0..=5000.0).contains(&rtt_ms) {
            self.cdp_rtt_ms_ewma = if self.cdp_rtt_ms_ewma == 0.0 {
                rtt_ms
            } else {
                self.cdp_rtt_ms_ewma * 0.7 + rtt_ms * 0.3
            };
        }
    }

    fn every_nth_for_tier(&self, tier: usize) -> u8 {
        match self.render_scale {
            RenderScale::Fixed(_) => 1,
            RenderScale::Auto => RENDER_TIER_EVERY_NTH.get(tier).copied().unwrap_or(1),
        }
    }

    fn every_nth_frame(&self) -> u8 {
        self.every_nth_for_tier(self.tier)
    }

    fn render_dpr_for_tier(&self, tier: usize, layout_scale: f64, zoom_pct: u16) -> f64 {
        let eff_layout = effective_scale(layout_scale, zoom_pct);
        match self.render_scale {
            RenderScale::Fixed(fixed) => {
                (fixed * (zoom_pct as f64 / 100.0)).clamp(0.25, eff_layout.max(fixed))
            }
            RenderScale::Auto => {
                let ratio = RENDER_TIER_RATIOS.get(tier).copied().unwrap_or(1.0);
                // Never drop below 1.0 DPR automatically: sub-1x rendering makes text
                // blurry on 1x displays; only manual --render-scale can go below 1.0.
                let floor = eff_layout.min(1.0);
                (eff_layout * ratio).clamp(floor, eff_layout)
            }
        }
    }

    fn render_dpr(&self, layout_scale: f64, zoom_pct: u16) -> f64 {
        self.render_dpr_for_tier(self.tier, layout_scale, zoom_pct)
    }

    fn ack_pacing(
        &self,
        focused: bool,
        overlay_open: bool,
        last_activity: Instant,
        last_substantial_change: Instant,
        now: Instant,
    ) -> (Duration, Duration) {
        let min_interval = Duration::from_secs_f64(1.0 / (self.max_fps.max(1) as f64));
        let act_elapsed = now.saturating_duration_since(last_activity);
        let sub_elapsed = now.saturating_duration_since(last_substantial_change);
        let target_interval = if !focused {
            Duration::from_millis(500).max(min_interval)
        } else if overlay_open {
            Duration::from_millis(400).max(min_interval)
        } else if act_elapsed <= Duration::from_millis(500) {
            min_interval
        } else if sub_elapsed <= Duration::from_millis(1500) {
            min_interval.max(Duration::from_millis(66))
        } else if act_elapsed <= Duration::from_secs(2) {
            min_interval.max(Duration::from_millis(100))
        } else {
            min_interval.max(Duration::from_millis(400))
        };

        let cost_excess = (self.last_frame_cost_ms - 20.0).max(0.0);
        let rtt_excess = (self.cdp_rtt_ms_ewma - 60.0).max(0.0);
        let cooldown_ms = (cost_excess * 1.25 + rtt_excess * 0.5).min(300.0);
        (target_interval, Duration::from_millis(cooldown_ms as u64))
    }

    fn step_tier(
        &mut self,
        dir: isize,
        layout_scale: f64,
        zoom_pct: u16,
        now: Instant,
    ) -> Option<ScreencastAction> {
        let old_dpr = self.render_dpr(layout_scale, zoom_pct);
        let old_nth = self.every_nth_frame();
        let max_tier = RENDER_TIER_RATIOS.len() - 1;
        let mut candidate = self.tier;
        loop {
            let next = if dir > 0 {
                if candidate >= max_tier {
                    return None;
                }
                candidate + 1
            } else {
                if candidate == 0 {
                    return None;
                }
                candidate - 1
            };
            candidate = next;
            let new_dpr = self.render_dpr_for_tier(candidate, layout_scale, zoom_pct);
            let new_nth = self.every_nth_for_tier(candidate);
            let dpr_changed = (new_dpr - old_dpr).abs() > 1e-6;
            if dpr_changed || new_nth != old_nth {
                self.tier = candidate;
                self.last_tier_change = Some(now);
                return Some(if dpr_changed {
                    ScreencastAction::UpdateMetricsAndScreencast
                } else {
                    ScreencastAction::RestartScreencast
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_frame(
        &mut self,
        encoded_len: usize,
        decode_total_ms: f64,
        layers_ms: f64,
        is_noop: bool,
        changed_px: usize,
        force_whole: bool,
        layout_scale: f64,
        zoom_pct: u16,
        now: Instant,
    ) -> Option<ScreencastAction> {
        if now.saturating_duration_since(self.last_frame_at) > Duration::from_secs(2) {
            self.heavy_streak = 0;
            self.slow_streak = 0;
        }
        self.last_frame_at = now;
        self.last_frame_done_at = now;

        // Use pure CPU/client pipeline time (plus CDP RTT below) rather than
        // ack-to-frame wall time, which includes idle time when the page isn't painting.
        let client_ms = decode_total_ms + layers_ms;
        self.last_frame_cost_ms = client_ms;

        let substantial = !is_noop && changed_px >= SUBSTANTIAL_PX;
        if !is_noop {
            self.last_any_change_at = now;
        }
        if force_whole || is_noop {
            return None;
        }

        if self.pref == ScreencastFormat::Auto && self.active == ActiveFormat::Png {
            let is_heavy =
                encoded_len >= HEAVY_PNG_BYTES || decode_total_ms >= 20.0 || client_ms >= 35.0;
            let is_burst_candidate =
                substantial && (encoded_len >= BURST_PNG_BYTES || decode_total_ms >= 15.0);
            if is_burst_candidate {
                self.recent_frames.push_back(now);
            }
            while self
                .recent_frames
                .front()
                .is_some_and(|t| now.saturating_duration_since(*t) > Duration::from_millis(500))
            {
                self.recent_frames.pop_front();
            }
            if is_heavy {
                self.heavy_streak = self.heavy_streak.saturating_add(1);
            } else {
                self.heavy_streak = 0;
            }
            if self.heavy_streak >= 3 || self.recent_frames.len() >= 4 {
                self.active = ActiveFormat::Jpeg;
                self.heavy_streak = 0;
                self.slow_streak = 0;
                self.recent_frames.clear();
                self.last_downgrade = Some(now);
                return Some(ScreencastAction::RestartScreencast);
            }
        }

        if self.render_scale == RenderScale::Auto {
            let format_settled =
                self.pref != ScreencastFormat::Auto || self.active == ActiveFormat::Jpeg;
            let tier_cooldown_ok = self
                .last_tier_change
                .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(1500));
            let is_overloaded = client_ms >= 30.0 || self.cdp_rtt_ms_ewma >= 80.0;
            let is_very_fast = client_ms <= 12.0 && self.cdp_rtt_ms_ewma <= 30.0;

            if format_settled && tier_cooldown_ok && is_overloaded {
                self.slow_streak = self.slow_streak.saturating_add(1);
                self.fast_streak = 0;
                if self.slow_streak >= 3 {
                    self.slow_streak = 0;
                    return self.step_tier(1, layout_scale, zoom_pct, now);
                }
            } else if is_very_fast && self.tier > 0 {
                self.fast_streak = self.fast_streak.saturating_add(1);
                self.slow_streak = 0;
                let upgrade_cooldown_ok = self
                    .last_tier_change
                    .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(5));
                if self.fast_streak >= 5 && upgrade_cooldown_ok {
                    self.fast_streak = 0;
                    return self.step_tier(-1, layout_scale, zoom_pct, now);
                }
            } else {
                self.slow_streak = 0;
                self.fast_streak = 0;
            }
        }
        None
    }

    fn maybe_idle_upgrade(
        &mut self,
        last_scroll_input: Instant,
        force_whole: bool,
        now: Instant,
    ) -> Option<ActiveFormat> {
        if self.pref != ScreencastFormat::Auto || force_whole || self.active != ActiveFormat::Jpeg {
            return None;
        }
        if self
            .last_downgrade
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(1500))
        {
            return None;
        }
        if now.saturating_duration_since(self.last_any_change_at) >= Duration::from_millis(500)
            && now.saturating_duration_since(last_scroll_input) >= Duration::from_millis(500)
        {
            self.active = ActiveFormat::Png;
            self.heavy_streak = 0;
            self.recent_frames.clear();
            return Some(ActiveFormat::Png);
        }
        None
    }
}

enum DecodedPayload {
    WholePng {
        png_bytes: Vec<u8>,
    },
    Rgb {
        png_bytes: Option<Vec<u8>>,
        w: u32,
        h: u32,
        rgb: Vec<u8>,
    },
}

struct DecodedFrame {
    gen: u64,
    session_id: String,
    scroll_y: Option<i32>,
    b64_len: usize,
    encoded_len: usize,
    b64_ms: f64,
    decode_ms: f64,
    is_jpeg: bool,
    payload: DecodedPayload,
}

#[derive(Default)]
struct DecodeSlot {
    pending: Option<DecodeRequest>,
    shutdown: bool,
}

struct FrameDecoderThread {
    slot: Arc<(Mutex<DecodeSlot>, Condvar)>,
    in_flight: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl FrameDecoderThread {
    fn spawn(tx: mpsc::Sender<AppEvent>) -> Self {
        let slot = Arc::new((Mutex::new(DecodeSlot::default()), Condvar::new()));
        let in_flight = Arc::new(AtomicBool::new(false));
        let bg_slot = Arc::clone(&slot);
        let bg_flag = Arc::clone(&in_flight);
        let handle = thread::spawn(move || loop {
            let req = {
                let (lock, cvar) = &*bg_slot;
                let Ok(mut guard) = lock.lock() else {
                    break;
                };
                while guard.pending.is_none() && !guard.shutdown {
                    guard = match cvar.wait(guard) {
                        Ok(g) => g,
                        Err(_) => return,
                    };
                }
                if guard.shutdown {
                    break;
                }
                guard.pending.take()
            };
            let Some(req) = req else {
                continue;
            };
            if let Some(decoded) = decode_request(req) {
                let _ = tx.send(AppEvent::FrameDecoded(decoded));
            }
            let (lock, _) = &*bg_slot;
            if let Ok(guard) = lock.lock() {
                if guard.pending.is_none() {
                    bg_flag.store(false, Ordering::Release);
                }
            }
        });
        Self {
            slot,
            in_flight,
            handle: Some(handle),
        }
    }

    fn submit(&self, req: DecodeRequest) {
        let (lock, cvar) = &*self.slot;
        if let Ok(mut guard) = lock.lock() {
            guard.pending = Some(req);
            self.in_flight.store(true, Ordering::Release);
            cvar.notify_all();
        }
    }

    fn clear_pending(&self) {
        let (lock, _) = &*self.slot;
        if let Ok(mut guard) = lock.lock() {
            guard.pending = None;
        }
    }

    fn is_busy(&self) -> bool {
        self.in_flight.load(Ordering::Acquire)
    }

    fn shutdown(mut self) {
        let (lock, cvar) = &*self.slot;
        if let Ok(mut guard) = lock.lock() {
            guard.pending = None;
            guard.shutdown = true;
            cvar.notify_all();
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn decode_request(req: DecodeRequest) -> Option<DecodedFrame> {
    let t0 = Instant::now();
    let raw_bytes = base64::decode(&req.data_b64).ok()?;
    let b64_ms = ms_f64(t0.elapsed());
    let b64_len = req.data_b64.len();
    let encoded_len = raw_bytes.len();
    let is_jpeg_magic = raw_bytes.starts_with(&[0xFF, 0xD8]);
    if req.force_whole && !is_jpeg_magic {
        return Some(DecodedFrame {
            gen: req.gen,
            session_id: req.session_id,
            scroll_y: req.scroll_y,
            b64_len,
            encoded_len,
            b64_ms,
            decode_ms: 0.0,
            is_jpeg: false,
            payload: DecodedPayload::WholePng {
                png_bytes: raw_bytes,
            },
        });
    }
    let t_dec0 = Instant::now();
    let (w, h, rgb, is_jpeg) = graphics::decode_image_rgb(&raw_bytes).ok()?;
    let decode_ms = ms_f64(t_dec0.elapsed());
    let (cw, cropped) = WindowTracker::crop_rgb_if_clamped(rgb, w, h, req.max_width_px);
    Some(DecodedFrame {
        gen: req.gen,
        session_id: req.session_id,
        scroll_y: req.scroll_y,
        b64_len,
        encoded_len,
        b64_ms,
        decode_ms,
        is_jpeg,
        payload: DecodedPayload::Rgb {
            png_bytes: if is_jpeg { None } else { Some(raw_bytes) },
            w: cw,
            h,
            rgb: cropped,
        },
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JumpDest {
    Caret { extend_selection: bool },
    Visual,
    Link { new_tab: bool },
}

struct JumpSession {
    dest: JumpDest,
    return_mode: Mode,
    query: String,
    gen: u64,
    candidates: Option<Vec<hints::JumpCandidate>>,
    scroll_x: i32,
    scroll_y: i32,
    hints: Option<HintSession>,
}

impl JumpSession {
    fn new(dest: JumpDest, return_mode: Mode) -> Self {
        Self {
            dest,
            return_mode,
            query: String::new(),
            gen: 0,
            candidates: None,
            scroll_x: 0,
            scroll_y: 0,
            hints: None,
        }
    }
}

enum CookieReqKind {
    Picker,
    ClearDomain(String),
}

enum PendingEditor {
    Reader,
    Input { kind: String, value: String },
}

enum EvalKind {
    Title,
    Hints { new_tab: bool, yank: bool },
    FocusInput,
    CheckInsert,
    ReadInputForEditor,
    LinkPicker,
    OutlinePicker,
    TextJump { gen: u64 },
    LiveSearch { gen: u64 },
    Reader { text_mode: bool },
    ReaderSwitchToText,
    SnapCursor,
    CaretRect,
    YankUnderCursor,
    StuckProbe,
}

struct AppState {
    mode: Mode,
    overlay: Overlay,
    keymap: NormalKeymap,
    tabs: TabManager,
    hints: Option<HintSession>,
    jump: Option<JumpSession>,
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
    pending_cookies: HashMap<u64, CookieReqKind>,
    pending_window_req: Option<u64>,
    pending_resize: Option<Instant>,
    stuck_probe: Option<StuckProbe>,
    initial_url: String,
    initial_navigated: bool,
    user_agent: Option<String>,
    frame_gen: u64,
    ready_frame: Option<DecodedFrame>,
    last_scroll_y: Option<i32>,
    pending_scroll: (i32, i32),
    click_tracker: ClickTracker,
    last_mouse_css: Option<(i32, i32)>,
    has_selection: bool,
    caret_selecting: bool,
    caret_height: i32,
    caret_count: Option<u32>,
    after_click: ClickBehavior,
    screencast: ScreencastController,
    profile_dir: std::path::PathBuf,
    open_picker_new_tab: Option<bool>,
    live_search_active: bool,
    live_search_gen: u64,
    launch_chrome_on_exit: bool,
    reader_overlay_active: bool,
    suspended_reader: Option<ReaderState>,
    last_reader_article: Option<ExtractedArticle>,
    pending_editor: Option<PendingEditor>,
    last_cdp_frame_at: Instant,
    pending_load_check: Option<Instant>,
    ui_dirty: bool,
    quit: bool,
}

impl AppState {
    fn new(args: &CliArgs, profile_dir: std::path::PathBuf) -> Self {
        Self {
            mode: Mode::Normal,
            overlay: Overlay::None,
            keymap: NormalKeymap::default(),
            tabs: TabManager::new(),
            hints: None,
            jump: None,
            cursor: VisualCursor::new(),
            show_top_bar: !args.no_top_bar,
            spinner_tick: 0,
            zoom_pct: 100,
            scroll_pct: 0,
            status_notice: None,
            last_search: String::new(),
            last_yank: None,
            pending_clip_open: None,
            pending_attaches: HashMap::new(),
            pending_evals: HashMap::new(),
            pending_cookies: HashMap::new(),
            pending_window_req: None,
            pending_resize: None,
            stuck_probe: None,
            initial_url: args.url.clone(),
            initial_navigated: false,
            user_agent: None,
            frame_gen: 0,
            ready_frame: None,
            last_scroll_y: None,
            pending_scroll: (0, 0),
            click_tracker: ClickTracker::default(),
            last_mouse_css: None,
            has_selection: false,
            caret_selecting: false,
            caret_height: 18,
            caret_count: None,
            after_click: args.after_click,
            screencast: ScreencastController::new(
                args.format,
                args.quality,
                args.render_scale,
                args.max_fps,
            ),
            profile_dir,
            open_picker_new_tab: None,
            live_search_active: false,
            live_search_gen: 0,
            launch_chrome_on_exit: false,
            reader_overlay_active: false,
            suspended_reader: None,
            last_reader_article: None,
            pending_editor: None,
            last_cdp_frame_at: Instant::now(),
            pending_load_check: None,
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
    profile::ensure_secure_dir(&profile_dir)?;

    let mut raw_tty = RawTty::enter()?;
    let (caps, mut local_tx) = graphics::probe_terminal_caps()?;
    let mut term_size = TermSize::query()?;
    let mut cached_cell_px = term_size.cell_px();
    let mut layout_scale = args
        .scale
        .unwrap_or_else(|| cli::resolve_default_scale(cached_cell_px.0, cached_cell_px.1));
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
                "layout_scale": layout_scale,
            }),
        );
    }
    raw_tty
        .enter_alt_screen(caps.pixel_mouse)
        .map_err(|e| format!("failed to enter alt screen: {e}"))?;

    let (mut chrome, cdp_reader) =
        ChromeClient::connect_or_spawn(&chrome_bin, &profile_dir, layout_scale, args.no_autoplay)?;

    let (tx, rx) = mpsc::channel::<AppEvent>();
    let input_paused = Arc::new(AtomicBool::new(false));
    let input_is_paused = Arc::new(AtomicBool::new(false));
    spawn_cdp_reader(cdp_reader, tx.clone());
    spawn_input_reader(
        tx.clone(),
        Arc::clone(&input_paused),
        Arc::clone(&input_is_paused),
    );
    let decoder = FrameDecoderThread::spawn(tx.clone());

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
    let mut state = AppState::new(&args, profile_dir.clone());

    let version_id = chrome.send("Browser.getVersion", json!({}), None)?;
    chrome.send(
        "Target.setDiscoverTargets",
        json!({ "discover": true }),
        None,
    )?;
    let get_targets_id = chrome.send("Target.getTargets", json!({}), None)?;

    let mut last_activity = Instant::now();
    let mut last_scroll_input = Instant::now() - Duration::from_secs(1);
    let mut last_substantial_change = Instant::now();
    let mut last_mouse_hover = Instant::now() - Duration::from_secs(1);
    let mut last_ack = Instant::now() - Duration::from_secs(1);
    let mut last_resize_poll = Instant::now();
    let mut last_spinner = Instant::now();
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

        let batch_start_gen = state.frame_gen;
        let mut newest_frame: Option<(u64, String, String, Option<i32>)> = None;
        let mut extra_out = Vec::new();
        let mut last_mouse_move: Option<MouseEvent> = None;
        let mut wheel_delta: i32 = 0;
        let mut last_wheel_pos: Option<(u16, u16, Modifiers)> = None;

        for ev in batch {
            match ev {
                AppEvent::Term(tev) => match tev {
                    TermEvent::Focus(f) => focused = f,
                    TermEvent::ClipboardRead(text) => {
                        last_activity = Instant::now();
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
                        last_activity = Instant::now();
                        handle_paste(&mut state, &mut chrome, &text);
                    }
                    TermEvent::Mouse(m) => {
                        if matches!(state.overlay, Overlay::ContextMenu(_)) {
                            last_activity = Instant::now();
                            handle_context_menu_mouse(
                                &mut state,
                                &m,
                                &mut chrome,
                                term_size,
                                caps.pixel_mouse,
                                &mut extra_out,
                            );
                        } else if matches!(state.overlay, Overlay::None)
                            && !matches!(
                                state.mode,
                                Mode::Visual | Mode::Caret | Mode::Hints | Mode::Jump
                            )
                        {
                            match m.kind {
                                MouseKind::Move(buttons) => {
                                    if buttons != 0 {
                                        last_activity = Instant::now();
                                    }
                                    last_mouse_move = Some(m);
                                }
                                MouseKind::WheelUp => {
                                    last_activity = Instant::now();
                                    last_scroll_input = Instant::now();
                                    wheel_delta -= 120;
                                    last_wheel_pos = Some((m.x, m.y, m.mods));
                                }
                                MouseKind::WheelDown => {
                                    last_activity = Instant::now();
                                    last_scroll_input = Instant::now();
                                    wheel_delta += 120;
                                    last_wheel_pos = Some((m.x, m.y, m.mods));
                                }
                                _ => {
                                    last_activity = Instant::now();
                                    if let Some(sid) = state.tabs.active_session_id() {
                                        if let Some(mv) = last_mouse_move.take() {
                                            dispatch_mouse(
                                                &mut chrome,
                                                sid,
                                                &mv,
                                                term_size,
                                                state.row_offset(),
                                                state.viewport_rows(term_size.rows),
                                                caps.pixel_mouse,
                                                layout_scale,
                                                state.zoom_pct,
                                                &mut state.click_tracker,
                                                &mut state.last_mouse_css,
                                            );
                                        }
                                        dispatch_mouse(
                                            &mut chrome,
                                            sid,
                                            &m,
                                            term_size,
                                            state.row_offset(),
                                            state.viewport_rows(term_size.rows),
                                            caps.pixel_mouse,
                                            layout_scale,
                                            state.zoom_pct,
                                            &mut state.click_tracker,
                                            &mut state.last_mouse_css,
                                        );
                                    }
                                }
                            }
                        }
                    }
                    TermEvent::Key(key) => {
                        last_activity = Instant::now();
                        last_scroll_input = Instant::now();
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
                            layout_scale,
                            &mut window_tracker,
                            &mut layers,
                            &mut extra_out,
                        );
                    }
                },
                AppEvent::CdpClosed => {
                    if !chrome.received_any() {
                        decoder.shutdown();
                        writer.shutdown();
                        return Err("Chrome host closed before responding".to_string());
                    }
                    state.quit = true;
                }
                AppEvent::WriterIdle => {}
                AppEvent::FrameDecoded(df) => {
                    if df.gen == state.frame_gen
                        && Some(df.session_id.as_str()) == state.tabs.active_session_id()
                    {
                        state.ready_frame = Some(df);
                    }
                }
                AppEvent::Cdp(mut msg) => {
                    chrome.mark_received();
                    handle_cdp_message(
                        &mut state,
                        &mut msg,
                        version_id,
                        get_targets_id,
                        &mut chrome,
                        term_size,
                        layout_scale,
                        &mut window_tracker,
                        &mut layers,
                        &mut newest_frame,
                        &mut extra_out,
                    )?;
                }
            }
        }

        if state.frame_gen != batch_start_gen {
            decoder.clear_pending();
        }

        if state.quit {
            break;
        }

        if let Some(sid) = state.tabs.active_session_id() {
            let row_offset = state.row_offset();
            let vp_rows = state.viewport_rows(term_size.rows);
            if let Some(m) = last_mouse_move {
                let is_hover = matches!(m.kind, MouseKind::Move(0));
                if !is_hover || last_mouse_hover.elapsed() >= Duration::from_millis(33) {
                    if is_hover {
                        last_mouse_hover = Instant::now();
                    }
                    dispatch_mouse(
                        &mut chrome,
                        sid,
                        &m,
                        term_size,
                        row_offset,
                        vp_rows,
                        caps.pixel_mouse,
                        layout_scale,
                        state.zoom_pct,
                        &mut state.click_tracker,
                        &mut state.last_mouse_css,
                    );
                }
            }
            if state.pending_scroll != (0, 0) {
                let (raw_dx, raw_dy) = std::mem::take(&mut state.pending_scroll);
                let (_, cell_h) = term_size.cell_px();
                let vp_height_px = (vp_rows as u32) * (cell_h as u32);
                let (css_w, css_h) = zoomed_css_dims(
                    term_size.width_px,
                    vp_height_px,
                    layout_scale,
                    state.zoom_pct,
                );
                let max_dx = (css_w as i32 / 3).max(160);
                let max_dy = (css_h as i32 / 3).max(160);
                let dx = raw_dx.clamp(-max_dx, max_dx);
                let dy = raw_dy.clamp(-max_dy, max_dy);
                let _ = chrome.send(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseWheel",
                        "x": (css_w / 2) as i32,
                        "y": (css_h / 2) as i32,
                        "deltaX": dx,
                        "deltaY": dy,
                    }),
                    Some(sid),
                );
            }
            if wheel_delta != 0 {
                if let Some((wx, wy, wmods)) = last_wheel_pos {
                    if let Some((cx, cy)) = mouse_to_css(
                        wx,
                        wy,
                        term_size,
                        row_offset,
                        vp_rows,
                        caps.pixel_mouse,
                        layout_scale,
                        state.zoom_pct,
                    ) {
                        let _ = chrome.send(
                            "Input.dispatchMouseEvent",
                            json!({
                                "type": "mouseWheel",
                                "x": cx,
                                "y": cy,
                                "deltaX": 0,
                                "deltaY": wheel_delta,
                                "modifiers": chrome::cdp_modifiers(wmods),
                            }),
                            Some(sid),
                        );
                    }
                }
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

        let effective_force_whole = force_whole;
        if let Some((gen, sid, data_b64, scroll_y)) = newest_frame.take() {
            if gen == state.frame_gen && Some(sid.as_str()) == state.tabs.active_session_id() {
                decoder.submit(DecodeRequest {
                    gen,
                    session_id: sid,
                    data_b64,
                    scroll_y,
                    force_whole: effective_force_whole,
                    max_width_px: term_size.width_px as u32,
                });
            }
        }

        let mut frame_buf = extra_out;
        let row_offset = state.row_offset();
        let vp_rows = state.viewport_rows(term_size.rows);

        if writer.is_idle() {
            if let Some(df) = state.ready_frame.take() {
                if df.gen == state.frame_gen
                    && Some(df.session_id.as_str()) == state.tabs.active_session_id()
                {
                    let render_dpr = state.screencast.render_dpr(layout_scale, state.zoom_pct);
                    let scroll_dy_hint = match (state.last_scroll_y, df.scroll_y) {
                        (Some(prev), Some(curr)) if curr != prev => {
                            Some(((curr - prev) as f64 * render_dpr).round() as i32)
                        }
                        _ => None,
                    };
                    if df.scroll_y.is_some() {
                        state.last_scroll_y = df.scroll_y;
                    }
                    let detect_scroll = scroll_dy_hint.is_some()
                        || last_scroll_input.elapsed() <= Duration::from_millis(300);
                    let encoded_len = df.encoded_len;
                    let decode_total_ms = df.b64_ms + df.decode_ms;
                    let (mode, changed_px, layers_ms) = render_decoded_frame(
                        df,
                        term_size,
                        row_offset,
                        vp_rows,
                        effective_force_whole,
                        detect_scroll,
                        scroll_dy_hint,
                        &mut layers,
                        &mut local_tx,
                        &mut frame_buf,
                    );
                    if mode != "noop" && changed_px >= SUBSTANTIAL_PX {
                        last_substantial_change = Instant::now();
                    }
                    let now = Instant::now();
                    if let Some(action) = state.screencast.on_frame(
                        encoded_len,
                        decode_total_ms,
                        layers_ms,
                        mode == "noop",
                        changed_px,
                        effective_force_whole,
                        layout_scale,
                        state.zoom_pct,
                        now,
                    ) {
                        if let Some(sid) = state.tabs.active_session_id() {
                            match action {
                                ScreencastAction::RestartScreencast => {
                                    let _ = start_screencast(
                                        &mut chrome,
                                        sid,
                                        term_size,
                                        vp_rows,
                                        layout_scale,
                                        state.zoom_pct,
                                        &state.screencast,
                                    );
                                }
                                ScreencastAction::UpdateMetricsAndScreencast => {
                                    let _ = resize_viewport_zoomed(
                                        &mut chrome,
                                        sid,
                                        term_size,
                                        vp_rows,
                                        layout_scale,
                                        state.zoom_pct,
                                        &state.screencast,
                                        &mut window_tracker,
                                    );
                                }
                            }
                        }
                    }
                }
            } else if !decoder.is_busy() {
                if state
                    .screencast
                    .maybe_idle_upgrade(last_scroll_input, effective_force_whole, Instant::now())
                    .is_some()
                {
                    if let Some(sid) = state.tabs.active_session_id() {
                        let _ = start_screencast(
                            &mut chrome,
                            sid,
                            term_size,
                            vp_rows,
                            layout_scale,
                            state.zoom_pct,
                            &state.screencast,
                        );
                    }
                }
                let idle_start = Instant::now();
                let before = frame_buf.len();
                if layers.maybe_idle_flatten(row_offset, &mut local_tx, &mut frame_buf)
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
        }

        if let Overlay::Picker(ref mut picker) = state.overlay {
            let area = Rect::new(0, 0, term_size.cols, term_size.rows);
            picker.update_preview(area, &mut local_tx, &mut frame_buf);
        }

        if let Some(edit_kind) = state.pending_editor.take() {
            input_paused.store(true, Ordering::Release);
            let pause_deadline = Instant::now() + Duration::from_millis(120);
            while !input_is_paused.load(Ordering::Acquire) && Instant::now() < pause_deadline {
                thread::sleep(Duration::from_millis(5));
            }
            let writer_deadline = Instant::now() + Duration::from_millis(200);
            while !writer.is_idle() && Instant::now() < writer_deadline {
                thread::sleep(Duration::from_millis(5));
            }
            raw_tty.suspend_for_child();
            let res: Result<Option<(String, String)>, String> = match edit_kind {
                PendingEditor::Reader => {
                    if let Overlay::Reader(ref r) = state.overlay {
                        r.open_in_editor().map(|()| None)
                    } else {
                        Ok(None)
                    }
                }
                PendingEditor::Input { kind, value } => {
                    reader::edit_in_external_editor(&value, "txt").map(|new_val| {
                        let cleaned = if kind == "input" {
                            new_val
                                .trim_end_matches("\r\n")
                                .trim_end_matches('\n')
                                .to_string()
                        } else {
                            new_val
                        };
                        Some((kind, cleaned))
                    })
                }
            };
            let _ = raw_tty.resume_from_child(caps.pixel_mouse);
            input_paused.store(false, Ordering::Release);
            let _ = terminal.clear();
            let mut reset_buf = Vec::new();
            layers.reset(&mut reset_buf);
            if !reset_buf.is_empty() {
                writer.submit(reset_buf);
            }
            match res {
                Ok(Some((_, new_val))) => {
                    if let Some(sid) = state.tabs.active_session_id() {
                        let expr = write_active_input_js(&new_val);
                        let _ = chrome.send(
                            "Runtime.evaluate",
                            json!({ "expression": expr }),
                            Some(sid),
                        );
                        state.set_notice("Updated input from $EDITOR");
                    }
                }
                Ok(None) => {}
                Err(err) => state.set_notice(err),
            }
            state.ui_dirty = true;
            continue;
        }

        if state.ui_dirty {
            draw_ui(&mut terminal, &mut state);
            frame_buf.extend_from_slice(&terminal.backend_mut().take_bytes());
            state.ui_dirty = false;
        }

        if !frame_buf.is_empty() {
            writer.submit(frame_buf);
        }

        if let Some(loaded_at) = state.pending_load_check {
            if focused
                && loaded_at.elapsed() >= Duration::from_millis(1500)
                && state.last_cdp_frame_at < loaded_at
            {
                state.pending_load_check = None;
                if let Some(sid) = state.tabs.active_session_id() {
                    let _ = start_screencast(
                        &mut chrome,
                        sid,
                        term_size,
                        vp_rows,
                        layout_scale,
                        state.zoom_pct,
                        &state.screencast,
                    );
                }
            }
        }

        if let Some(sid) = state.tabs.active_session_id() {
            let now = Instant::now();
            let overlay_open = !matches!(state.overlay, Overlay::None);
            let (ack_interval, cooldown) = state.screencast.ack_pacing(
                focused,
                overlay_open,
                last_activity,
                last_substantial_change,
                now,
            );
            if writer.is_idle()
                && !decoder.is_busy()
                && state.ready_frame.is_none()
                && !chrome.ack_queue.is_empty()
                && now.saturating_duration_since(last_ack) >= ack_interval
                && now.saturating_duration_since(state.screencast.last_frame_done_at) >= cooldown
            {
                if let Ok(true) = chrome.ack_one_for_session(sid) {
                    state.screencast.on_ack_sent(now);
                    if crate::trace::is_enabled() {
                        crate::trace::log(
                            "ack",
                            json!({
                                "count": 1,
                                "interval_ms": ack_interval.as_millis() as u64,
                                "cooldown_ms": cooldown.as_millis() as u64,
                                "chrome_ms": (state.screencast.chrome_frame_ms_ewma * 100.0).round() / 100.0,
                                "cdp_rtt_ms": (state.screencast.cdp_rtt_ms_ewma * 100.0).round() / 100.0,
                            }),
                        );
                    }
                }
                last_ack = now;
            }
        }

        if tty::take_resized() || last_resize_poll.elapsed() >= Duration::from_millis(100) {
            last_resize_poll = Instant::now();
            if let Ok(new_size) = TermSize::poll_ioctl(cached_cell_px) {
                if new_size != term_size {
                    term_size = new_size;
                    cached_cell_px = term_size.cell_px();
                    if args.scale.is_none() {
                        layout_scale =
                            cli::resolve_default_scale(cached_cell_px.0, cached_cell_px.1);
                    }
                    terminal.backend_mut().resize(
                        term_size.cols,
                        term_size.rows,
                        term_size.width_px,
                        term_size.height_px,
                    );
                    let _ = terminal.autoresize();
                    let mut out = Vec::new();
                    reset_viewport_graphics(
                        &mut state,
                        &mut layers,
                        term_size,
                        layout_scale,
                        &mut out,
                    );
                    decoder.clear_pending();
                    state.ui_dirty = true;
                    if !out.is_empty() {
                        writer.submit(out);
                    }
                    // Debounce Chrome window + viewport resize so drag-resizing
                    // sends one clean update after the terminal settles.
                    state.pending_resize = Some(Instant::now() + Duration::from_millis(120));
                }
            }
        }

        if let Some(deadline) = state.pending_resize {
            if Instant::now() >= deadline {
                state.pending_resize = None;
                if let Some(sid) = state.tabs.active_session_id() {
                    let vp_rows = state.viewport_rows(term_size.rows);
                    let (_, cell_h) = term_size.cell_px();
                    let vp_height_px = (vp_rows as u32) * (cell_h as u32);
                    let (css_w, css_h) = zoomed_css_dims(
                        term_size.width_px,
                        vp_height_px,
                        layout_scale,
                        state.zoom_pct,
                    );
                    if crate::trace::is_enabled() {
                        crate::trace::log(
                            "resize",
                            json!({
                                "cols": term_size.cols,
                                "rows": term_size.rows,
                                "width_px": term_size.width_px,
                                "height_px": term_size.height_px,
                                "css_w": css_w,
                                "css_h": css_h,
                                "layout_scale": layout_scale,
                                "render_dpr": state.screencast.render_dpr(layout_scale, state.zoom_pct),
                            }),
                        );
                    }
                    let _ = resize_viewport_zoomed(
                        &mut chrome,
                        sid,
                        term_size,
                        vp_rows,
                        layout_scale,
                        state.zoom_pct,
                        &state.screencast,
                        &mut window_tracker,
                    );
                }
            }
        }
    }

    chrome.shutdown();
    decoder.shutdown();
    writer.shutdown();
    crate::trace::flush();
    drop(raw_tty);
    if state.launch_chrome_on_exit {
        let sock = profile::socket_path(&profile_dir);
        let singleton = profile_dir.join("SingletonLock");
        let deadline = Instant::now() + Duration::from_secs(5);
        while (sock.exists() || singleton.symlink_metadata().is_ok()) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(30));
        }
        if sock.exists() {
            eprintln!("chrominal: another chrominal window is still using this profile; close other windows before running :chrome");
        } else {
            let url = state.active_url().to_string();
            chrome::launch_gui(&chrome_bin, &profile_dir, Some(&url))?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_cdp_message(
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
    if let Some(id) = msg.get("id").and_then(|v| v.as_u64()) {
        if let Some(rtt_ms) = chrome.take_rtt_ms(id) {
            state.screencast.on_cdp_rtt(rtt_ms);
        }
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
                    chrome.send("Target.createTarget", json!({ "url": "about:blank" }), None)?;
                }
            }
            return Ok(());
        }
        if state.pending_window_req == Some(id) {
            state.pending_window_req = None;
            if let Some(wid) = msg.pointer("/result/windowId").and_then(|v| v.as_i64()) {
                wt.window_id = Some(wid);
                let (win_w, win_h) = wt.desired_window_bounds(wt.requested_viewport);
                let _ = chrome.send(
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
                    if wt.window_id.is_none() && state.pending_window_req.is_none() {
                        if let Ok(wid_req) = chrome.send(
                            "Browser.getWindowForTarget",
                            json!({ "targetId": tid }),
                            None,
                        ) {
                            state.pending_window_req = Some(wid_req);
                        }
                    }
                    let vp_rows = state.viewport_rows(term_size.rows);
                    resize_viewport_zoomed(
                        chrome,
                        sid,
                        term_size,
                        vp_rows,
                        scale,
                        state.zoom_pct,
                        &state.screencast,
                        wt,
                    )?;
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
        if let Some(cookie_kind) = state.pending_cookies.remove(&id) {
            handle_cookies_response(state, chrome, cookie_kind, msg);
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
                            scale: effective_scale(scale, state.zoom_pct),
                        };
                        if let Some(sess) = HintSession::from_json(val_str, new_tab, yank, grid) {
                            state.hints = Some(sess);
                            state.mode = Mode::Hints;
                            state.ui_dirty = true;
                        } else {
                            state.set_notice("No clickable elements");
                        }
                    }
                    EvalKind::FocusInput => {
                        let (cw, ch) = term_size.cell_px();
                        let grid = hints::GridMetrics {
                            cell_w: cw,
                            cell_h: ch,
                            row_offset: state.row_offset(),
                            cols: term_size.cols,
                            rows: term_size.rows,
                            scale: effective_scale(scale, state.zoom_pct),
                        };
                        if let Some(sess) = HintSession::from_json(val_str, false, false, grid) {
                            if sess.targets.len() == 1 {
                                let t = &sess.targets[0];
                                if let Some(sid) = state.tabs.active_session_id() {
                                    click_at(chrome, sid, t.x, t.y, "left");
                                }
                                state.mode = Mode::Insert;
                                state.ui_dirty = true;
                            } else {
                                state.hints = Some(sess);
                                state.mode = Mode::Hints;
                                state.ui_dirty = true;
                            }
                        } else {
                            state.set_notice("No visible inputs");
                        }
                    }
                    EvalKind::CheckInsert => {
                        if val_str == "1" {
                            if matches!(state.mode, Mode::Visual | Mode::Caret) {
                                state.cursor.encode_hide(extra_out);
                                state.caret_selecting = false;
                            }
                            state.mode = Mode::Insert;
                            state.ui_dirty = true;
                        } else if state.mode == Mode::Normal {
                            state.set_notice("No input focused (use gi or b)");
                        }
                    }
                    EvalKind::ReadInputForEditor => {
                        if let Ok(v) = serde_json::from_str::<Value>(val_str) {
                            if let (Some(kind), Some(value)) = (
                                v.get("kind").and_then(|s| s.as_str()),
                                v.get("value").and_then(|s| s.as_str()),
                            ) {
                                state.pending_editor = Some(PendingEditor::Input {
                                    kind: kind.to_string(),
                                    value: value.to_string(),
                                });
                            } else {
                                state.set_notice("No editable input focused");
                            }
                        } else {
                            state.set_notice("No editable input focused");
                        }
                    }
                    EvalKind::LinkPicker => {
                        let links = hints::parse_links_json(val_str);
                        if links.is_empty() {
                            state.set_notice("No links found");
                        } else {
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
                                        active_marker: false,
                                        thumbnail: None,
                                        preview_text: Some(preview),
                                    }
                                })
                                .collect();
                            state.overlay = Overlay::Picker(
                                PickerState::new("Links", items).with_compact_list(),
                            );
                            state.ui_dirty = true;
                        }
                    }
                    EvalKind::OutlinePicker => {
                        let outline = hints::parse_outline_json(val_str);
                        if outline.is_empty() {
                            state.set_notice("No headings or landmarks found");
                        } else {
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
                                        active_marker: false,
                                        thumbnail: None,
                                        preview_text: Some(preview),
                                    }
                                })
                                .collect();
                            state.overlay = Overlay::Picker(
                                PickerState::new("Outline", items).with_compact_list(),
                            );
                            state.ui_dirty = true;
                        }
                    }
                    EvalKind::TextJump { gen } => {
                        let matches_gen = state.jump.as_ref().is_some_and(|js| js.gen == gen);
                        if matches_gen {
                            let (cands, sx, sy) = hints::parse_jump_candidates_json(val_str);
                            if let Some(ref mut js) = state.jump {
                                js.candidates = Some(cands);
                                js.scroll_x = sx;
                                js.scroll_y = sy;
                            }
                            apply_jump_recompute(state, chrome, term_size, scale, extra_out);
                        }
                    }
                    EvalKind::LiveSearch { gen } => {
                        if gen == state.live_search_gen && state.live_search_active {
                            if let Overlay::Picker(ref mut p) = state.overlay {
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
                        }
                    }
                    EvalKind::Reader { text_mode } => {
                        if let Some(article) = ExtractedArticle::from_json(val_str) {
                            let pos = article.scroll_pos.clone();
                            state.last_reader_article = Some(article.clone());
                            if text_mode {
                                if state.reader_overlay_active {
                                    if let Some(sid) = state.tabs.active_session_id() {
                                        let _ = chrome.send(
                                            "Runtime.evaluate",
                                            json!({ "expression": reader::reader_overlay_remove_js(true) }),
                                            Some(sid),
                                        );
                                    }
                                    state.reader_overlay_active = false;
                                }
                                state.overlay = Overlay::Reader(ReaderState::new_at(article, pos));
                                state.ui_dirty = true;
                            } else if let Some(sid) = state.tabs.active_session_id() {
                                let expr = reader::reader_overlay_mount_js(&article, Some(&pos));
                                let _ = chrome.send(
                                    "Runtime.evaluate",
                                    json!({ "expression": expr }),
                                    Some(sid),
                                );
                                state.reader_overlay_active = true;
                                state.set_notice(
                                    "Reader overlay (Esc/gr: exit, Tab/gR: text reader)",
                                );
                            }
                        } else {
                            state.set_notice("Could not extract readable article");
                        }
                    }
                    EvalKind::ReaderSwitchToText => {
                        let pos = reader::ReaderScrollPos::from_json(val_str);
                        if let Some(art) = state.last_reader_article.clone() {
                            state.overlay = Overlay::Reader(ReaderState::new_at(art, pos));
                            state.ui_dirty = true;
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
                                    effective_scale(scale, state.zoom_pct),
                                    extra_out,
                                );
                                if let Some((ax, ay)) = state.cursor.anchor {
                                    if let Some(sid) = state.tabs.active_session_id() {
                                        update_visual_selection(
                                            chrome,
                                            sid,
                                            ax,
                                            ay,
                                            state.cursor.x,
                                            state.cursor.y,
                                        );
                                    }
                                }
                                state.ui_dirty = true;
                            }
                        }
                    }
                    EvalKind::CaretRect => {
                        if let Ok(v) = serde_json::from_str::<Value>(val_str) {
                            if let (Some(x), Some(y)) = (
                                v.get("x").and_then(|n| n.as_i64()),
                                v.get("y").and_then(|n| n.as_i64()),
                            ) {
                                state.cursor.x = x as i32;
                                state.cursor.y = y as i32;
                                if let Some(h) = v.get("h").and_then(|n| n.as_i64()) {
                                    if h >= 6 {
                                        state.caret_height = h as i32;
                                    }
                                }
                                if state.mode == Mode::Caret {
                                    let (cw, ch) = term_size.cell_px();
                                    state.cursor.encode_show_caret(
                                        cw,
                                        ch,
                                        state.row_offset(),
                                        effective_scale(scale, state.zoom_pct),
                                        state.caret_height,
                                        extra_out,
                                    );
                                    state.ui_dirty = true;
                                }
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
                            chrome.flush_and_clear_acks();
                            state.tabs.add_tab(
                                tid.to_string(),
                                url.to_string(),
                                title.to_string(),
                                opener,
                                true,
                            );
                            reset_viewport_graphics(state, layers, term_size, scale, extra_out);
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
            let active_sid = msg_sid.map(str::to_string);
            if active_sid.as_deref() == state.tabs.active_session_id() {
                let now = Instant::now();
                state.last_cdp_frame_at = now;
                state.screencast.on_cdp_frame_arrived(now);
                state.pending_load_check = None;
                let active_sid = active_sid.unwrap_or_default();
                if let Some(frame_id) = msg.pointer("/params/sessionId").and_then(|v| v.as_i64()) {
                    chrome.ack_queue.push_back((active_sid.clone(), frame_id));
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
                let sy = msg
                    .pointer("/params/metadata/scrollOffsetY")
                    .and_then(|v| v.as_f64())
                    .map(|v| v.round() as i32);
                let frame_id_log = msg.pointer("/params/sessionId").and_then(|v| v.as_i64());
                let dev_w_log = msg
                    .pointer("/params/metadata/deviceWidth")
                    .and_then(|v| v.as_f64());
                let dev_h_log = msg
                    .pointer("/params/metadata/deviceHeight")
                    .and_then(|v| v.as_f64());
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
                                "frame_id": frame_id_log,
                                "b64_len": data_b64.len(),
                                "scroll_y": sy,
                                "dev_w": dev_w_log,
                                "dev_h": dev_h_log,
                            }),
                        );
                    }
                    *newest_frame = Some((state.frame_gen, active_sid, data_b64, sy));
                }
            } else if let Some(sid) = active_sid {
                // Always ack stale frames from background tabs so Chrome doesn't stall.
                if let Some(frame_id) = msg.pointer("/params/sessionId").and_then(|v| v.as_i64()) {
                    let _ = chrome.send(
                        "Page.screencastFrameAck",
                        json!({ "sessionId": frame_id }),
                        Some(&sid),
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
                    if Some(sid) == state.tabs.active_session_id() {
                        state.last_scroll_y = None;
                        state.scroll_pct = 0;
                        state.has_selection = false;
                        state.reader_overlay_active = false;
                        state.last_reader_article = None;
                        state.screencast.clear_streak();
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
                if Some(sid) == state.tabs.active_session_id() {
                    state.pending_load_check = Some(Instant::now());
                }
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
            } else if name == "__chrominal_contextmenu" && !payload.is_empty() {
                open_context_menu(state, payload, term_size, scale);
            } else if name == "__chrominal_selection" {
                state.has_selection = payload == "1";
            } else if name == "__chrominal_scroll" {
                if msg_sid == state.tabs.active_session_id() {
                    if let Ok(pct) = payload.parse::<u8>() {
                        let pct = pct.min(100);
                        if state.scroll_pct != pct {
                            state.scroll_pct = pct;
                            state.ui_dirty = true;
                        }
                    }
                }
            } else if name == "__chrominal_focus" && state.mode != Mode::Browser {
                let editable = payload == "1";
                if editable && matches!(state.mode, Mode::Normal | Mode::Visual | Mode::Caret) {
                    if matches!(state.mode, Mode::Visual | Mode::Caret) {
                        state.cursor.encode_hide(extra_out);
                        state.caret_selecting = false;
                    }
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
    chrome: &mut ChromeClient,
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
    chrome: &mut ChromeClient,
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
    state.reader_overlay_active = false;
    state.last_reader_article = None;
    state.scroll_pct = 0;
    state.tabs.activate(new_idx);
    activate_current_tab_screencast(state, chrome, term_size, scale, wt, layers, extra_out);
    if let Some(sid) = state.tabs.active_session_id() {
        let _ = chrome.send(
            "Runtime.evaluate",
            json!({ "expression": "if (window.__chrominalReportScroll) window.__chrominalReportScroll()" }),
            Some(sid),
        );
    }
}

fn reset_viewport_graphics(
    state: &mut AppState,
    layers: &mut Layers,
    term_size: TermSize,
    scale: f64,
    out: &mut Vec<u8>,
) {
    state.frame_gen = state.frame_gen.wrapping_add(1);
    state.ready_frame = None;
    state.last_scroll_y = None;
    state.has_selection = false;
    state.click_tracker.reset();
    layers.reset(out);
    state.cursor.invalidate();
    if state.mode == Mode::Visual {
        let (cw, ch) = term_size.cell_px();
        state.cursor.encode_show(
            cw,
            ch,
            state.row_offset(),
            effective_scale(scale, state.zoom_pct),
            out,
        );
    } else if state.mode == Mode::Caret {
        let (cw, ch) = term_size.cell_px();
        state.cursor.encode_show_caret(
            cw,
            ch,
            state.row_offset(),
            effective_scale(scale, state.zoom_pct),
            state.caret_height,
            out,
        );
    }
    if let Overlay::Picker(ref mut p) = state.overlay {
        p.invalidate_previews();
    }
}

fn activate_current_tab_screencast(
    state: &mut AppState,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    wt: &mut WindowTracker,
    layers: &mut Layers,
    extra_out: &mut Vec<u8>,
) {
    reset_viewport_graphics(state, layers, term_size, scale, extra_out);
    chrome.flush_and_clear_acks();
    if let Some(tab) = state.tabs.active() {
        let _ = chrome.send(
            "Target.activateTarget",
            json!({ "targetId": tab.target_id }),
            None,
        );
        if let Some(sid) = tab.session_id.as_deref() {
            let _ = state.screencast.on_reset();
            let vp_rows = state.viewport_rows(term_size.rows);
            let _ = resize_viewport_zoomed(
                chrome,
                sid,
                term_size,
                vp_rows,
                scale,
                state.zoom_pct,
                &state.screencast,
                wt,
            );
        }
    }
    state.ui_dirty = true;
}

fn open_tab_picker(state: &mut AppState) {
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

fn open_bookmark_picker(state: &mut AppState, new_tab: bool) {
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

fn spawn_cdp_reader<R: std::io::Read + Send + 'static>(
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

fn spawn_input_reader(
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
fn handle_key(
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

fn handle_reader_key(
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

fn handle_jump_key(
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
            if matches!(js.dest, JumpDest::Link { .. }) {
                clear_link_jump_highlights(state, chrome);
            }
            state.mode = js.return_mode;
        } else {
            state.mode = Mode::Normal;
        }
        return;
    }

    match key.code {
        KeyCode::Backspace => {
            let (is_link, became_empty, has_cands) = if let Some(ref mut js) = state.jump {
                js.query.pop();
                let empty = js.query.is_empty();
                if empty {
                    js.candidates = None;
                    js.hints = None;
                    js.gen = js.gen.wrapping_add(1);
                }
                (
                    matches!(js.dest, JumpDest::Link { .. }),
                    empty,
                    js.candidates.is_some(),
                )
            } else {
                (false, false, false)
            };
            if became_empty {
                if is_link {
                    update_link_jump_highlights(state, chrome, "");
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
                        JumpDest::Visual | JumpDest::Caret { .. } => hints::text_jump_query_js(&q),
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

fn apply_jump_recompute(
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
                if matches!(js.dest, JumpDest::Link { .. }) {
                    clear_link_jump_highlights(state, chrome);
                }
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
            let link_q = if let Some(ref mut js) = state.jump {
                js.hints = Some(sess);
                matches!(js.dest, JumpDest::Link { .. }).then(|| js.query.clone())
            } else {
                None
            };
            if let Some(q) = link_q {
                update_link_jump_highlights(state, chrome, &q);
            }
            state.ui_dirty = true;
        }
        hints::JumpMatchResult::TooMany => {
            let link_q = if let Some(ref mut js) = state.jump {
                js.hints = None;
                matches!(js.dest, JumpDest::Link { .. }).then(|| js.query.clone())
            } else {
                None
            };
            if let Some(q) = link_q {
                update_link_jump_highlights(state, chrome, &q);
            }
            state.ui_dirty = true;
        }
    }
}

fn update_link_jump_highlights(state: &AppState, chrome: &mut ChromeClient, filter: &str) {
    if let Some(sid) = state.tabs.active_session_id() {
        let expr = hints::link_jump_highlight_js(filter);
        let _ = chrome.send("Runtime.evaluate", json!({ "expression": expr }), Some(sid));
    }
}

fn clear_link_jump_highlights(state: &AppState, chrome: &mut ChromeClient) {
    if let Some(sid) = state.tabs.active_session_id() {
        let _ = chrome.send(
            "Runtime.evaluate",
            json!({ "expression": hints::LINK_JUMP_CLEAR_HIGHLIGHT_JS }),
            Some(sid),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn complete_text_jump(
    state: &mut AppState,
    dest: JumpDest,
    target: &hints::HintTarget,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    extra_out: &mut Vec<u8>,
) {
    let (x, y) = (target.x, target.y);
    state.cursor.x = x;
    state.cursor.y = y;
    match dest {
        JumpDest::Link { new_tab } => {
            clear_link_jump_highlights(state, chrome);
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
        JumpDest::Visual => {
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
        }
        JumpDest::Caret { extend_selection } => {
            state.mode = Mode::Caret;
            state.cursor.anchor = None;
            state.caret_count = None;
            if extend_selection {
                extend_caret_to(state, chrome, x, y);
            } else {
                state.caret_selecting = false;
                snap_caret_at(state, chrome, x, y);
            }
        }
    }
    state.ui_dirty = true;
}

fn extend_caret_to(state: &mut AppState, chrome: &mut ChromeClient, x: i32, y: i32) {
    let Some(sid) = state.tabs.active_session_id().map(str::to_string) else {
        return;
    };
    let expr = format!(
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
    );
    if let Ok(eid) = chrome.send(
        "Runtime.evaluate",
        json!({ "expression": expr, "returnByValue": true }),
        Some(&sid),
    ) {
        state.pending_evals.insert(eid, EvalKind::CaretRect);
    }
}

fn snap_caret_to_active_selection(state: &mut AppState, chrome: &mut ChromeClient) {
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

fn handle_hints_key(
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

fn handle_visual_key(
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

    let mut moved = false;
    match (&key.code, key.mods.ctrl) {
        (KeyCode::Esc, _) => {
            if state.cursor.anchor.take().is_some() {
                return;
            }
            state.cursor.encode_hide(extra_out);
            state.mode = Mode::Normal;
            return;
        }
        (KeyCode::Char('f'), false) => {
            state.jump = Some(JumpSession::new(JumpDest::Visual, Mode::Visual));
            state.mode = Mode::Jump;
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
        (KeyCode::Enter, _) | (KeyCode::Char(' '), false) => {
            state.cursor.anchor = None;
            if let Some(ref s) = sid {
                click_at(chrome, s, state.cursor.x, state.cursor.y, "left");
            }
            if state.after_click == ClickBehavior::Normal {
                state.cursor.encode_hide(extra_out);
                state.mode = Mode::Normal;
                return;
            }
        }
        (KeyCode::Char('c'), false) => {
            state.cursor.anchor = None;
            state.mode = Mode::Caret;
            state.caret_selecting = false;
            state.caret_count = None;
            snap_caret_at(state, chrome, state.cursor.x, state.cursor.y);
            return;
        }
        (KeyCode::Char('m'), false) => {
            state.cursor.anchor = None;
            if let Some(ref s) = sid {
                click_at(chrome, s, state.cursor.x, state.cursor.y, "middle");
            }
            if state.after_click == ClickBehavior::Normal {
                state.cursor.encode_hide(extra_out);
                state.mode = Mode::Normal;
                return;
            }
        }
        (KeyCode::Char('R'), false) => {
            state.cursor.anchor = None;
            if let Some(ref s) = sid {
                click_at(chrome, s, state.cursor.x, state.cursor.y, "right");
            }
        }
        (KeyCode::Char('i'), false) => {
            state.cursor.anchor = None;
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
        (KeyCode::Char('s'), false) => {
            if state.cursor.anchor.take().is_none() {
                let (x, y) = (state.cursor.x, state.cursor.y);
                state.cursor.anchor = Some((x, y));
                if let Some(ref s) = sid {
                    update_visual_selection(chrome, s, x, y, x, y);
                }
            }
        }
        (KeyCode::Char('y'), false) => {
            state.cursor.anchor = None;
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
            .encode_place(cw, ch, state.row_offset(), eff_scale, extra_out);
        if let Some((ax, ay)) = state.cursor.anchor {
            if let Some(ref s) = sid {
                update_visual_selection(chrome, s, ax, ay, state.cursor.x, state.cursor.y);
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

fn update_visual_selection(
    chrome: &mut ChromeClient,
    sid: &str,
    ax: i32,
    ay: i32,
    cx: i32,
    cy: i32,
) {
    let expr = format!(
        "(() => {{ \
            const caretAt = (x, y) => {{ \
                if (document.caretRangeFromPoint) {{ const r = document.caretRangeFromPoint(x, y); return r ? {{ node: r.startContainer, offset: r.startOffset }} : null; }} \
                if (document.caretPositionFromPoint) {{ const p = document.caretPositionFromPoint(x, y); return p ? {{ node: p.offsetNode, offset: p.offset }} : null; }} \
                return null; \
            }}; \
            const a = caretAt({ax}, {ay}), b = caretAt({cx}, {cy}); \
            if (a && b) {{ const s = window.getSelection(); if (s) s.setBaseAndExtent(a.node, a.offset, b.node, b.offset); }} \
        }})()"
    );
    let _ = chrome.send("Runtime.evaluate", json!({ "expression": expr }), Some(sid));
}

fn seed_cursor_from_mouse(state: &mut AppState, term_size: TermSize, scale: f64) {
    let (_, ch) = term_size.cell_px();
    let vp_height_px = (state.viewport_rows(term_size.rows) as u32) * (ch as u32);
    let (css_w, css_h) = zoomed_css_dims(term_size.width_px, vp_height_px, scale, state.zoom_pct);
    let (x, y) = state
        .last_mouse_css
        .unwrap_or(((css_w / 2) as i32, (css_h / 2) as i32));
    state.cursor.x = x.clamp(0, css_w.saturating_sub(1) as i32);
    state.cursor.y = y.clamp(0, css_h.saturating_sub(1) as i32);
}

fn handle_caret_key(
    state: &mut AppState,
    key: &KeyEvent,
    chrome: &mut ChromeClient,
    term_size: TermSize,
    scale: f64,
    extra_out: &mut Vec<u8>,
) {
    state.ui_dirty = true;
    if let KeyCode::Char(ch) = key.code {
        if !key.mods.ctrl
            && !key.mods.alt
            && ch.is_ascii_digit()
            && (ch != '0' || state.caret_count.is_some())
        {
            let digit = (ch as u8 - b'0') as u32;
            state.caret_count = Some(
                state
                    .caret_count
                    .unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(digit)
                    .min(200),
            );
            return;
        }
    }

    let count = state.caret_count.take().unwrap_or(1);
    let alter = if state.caret_selecting {
        "extend"
    } else {
        "move"
    };

    match (&key.code, key.mods.ctrl) {
        (KeyCode::Esc, _) => {
            if state.caret_selecting {
                state.caret_selecting = false;
                return;
            }
            state.cursor.encode_hide(extra_out);
            state.mode = Mode::Normal;
        }
        (KeyCode::Char('f'), false) => {
            state.jump = Some(JumpSession::new(
                JumpDest::Caret {
                    extend_selection: state.caret_selecting,
                },
                Mode::Caret,
            ));
            state.mode = Mode::Jump;
        }
        (KeyCode::Char('v'), false) => {
            state.caret_selecting = false;
            state.cursor.anchor = None;
            state.mode = Mode::Visual;
            let (cw, ch) = term_size.cell_px();
            state.cursor.encode_show(
                cw,
                ch,
                state.row_offset(),
                effective_scale(scale, state.zoom_pct),
                extra_out,
            );
        }
        (KeyCode::Char('s'), false) => {
            state.caret_selecting = !state.caret_selecting;
        }
        (KeyCode::Enter, _) | (KeyCode::Char(' '), false) => {
            state.caret_selecting = false;
            let (cx, cy) = (state.cursor.x + 2, state.cursor.y + state.caret_height / 2);
            if let Some(sid) = state.tabs.active_session_id() {
                click_at(chrome, sid, cx, cy, "left");
            }
            if state.after_click == ClickBehavior::Normal {
                state.cursor.encode_hide(extra_out);
                state.mode = Mode::Normal;
            }
        }
        (KeyCode::Char('m'), false) => {
            state.caret_selecting = false;
            let (cx, cy) = (state.cursor.x + 2, state.cursor.y + state.caret_height / 2);
            if let Some(sid) = state.tabs.active_session_id() {
                click_at(chrome, sid, cx, cy, "middle");
            }
            if state.after_click == ClickBehavior::Normal {
                state.cursor.encode_hide(extra_out);
                state.mode = Mode::Normal;
            }
        }
        (KeyCode::Char('R'), false) => {
            state.caret_selecting = false;
            let (cx, cy) = (state.cursor.x + 2, state.cursor.y + state.caret_height / 2);
            if let Some(sid) = state.tabs.active_session_id() {
                click_at(chrome, sid, cx, cy, "right");
            }
        }
        (KeyCode::Char('i'), false) => {
            state.caret_selecting = false;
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
        (KeyCode::Char('y'), false) => {
            state.caret_selecting = false;
            if let Some(sid) = state.tabs.active_session_id().map(str::to_string) {
                if let Ok(eid) = chrome.send(
                    "Runtime.evaluate",
                    json!({
                        "expression": "String(window.getSelection() || '')",
                        "returnByValue": true,
                    }),
                    Some(&sid),
                ) {
                    state.pending_evals.insert(eid, EvalKind::YankUnderCursor);
                }
            }
        }
        (KeyCode::Char('h'), false) | (KeyCode::Left, false) => {
            move_caret(state, chrome, alter, "backward", "character", count);
        }
        (KeyCode::Char('l'), false) | (KeyCode::Right, false) => {
            move_caret(state, chrome, alter, "forward", "character", count);
        }
        (KeyCode::Char('j'), false) | (KeyCode::Down, false) => {
            move_caret(state, chrome, alter, "forward", "line", count);
        }
        (KeyCode::Char('k'), false) | (KeyCode::Up, false) => {
            move_caret(state, chrome, alter, "backward", "line", count);
        }
        (KeyCode::Char('w'), false) => {
            move_caret(state, chrome, alter, "forward", "word", count);
        }
        (KeyCode::Char('b'), false) => {
            move_caret(state, chrome, alter, "backward", "word", count);
        }
        (KeyCode::Char('^'), false) | (KeyCode::Char('0'), false) | (KeyCode::Home, false) => {
            move_caret(state, chrome, alter, "backward", "lineboundary", 1);
        }
        (KeyCode::Char('$'), false) | (KeyCode::End, false) => {
            move_caret(state, chrome, alter, "forward", "lineboundary", 1);
        }
        (KeyCode::Char('{'), false) => {
            move_caret(state, chrome, alter, "backward", "paragraphboundary", count);
        }
        (KeyCode::Char('}'), false) => {
            move_caret(state, chrome, alter, "forward", "paragraphboundary", count);
        }
        _ => {}
    }
}

fn snap_caret_at(state: &mut AppState, chrome: &mut ChromeClient, x: i32, y: i32) {
    let Some(sid) = state.tabs.active_session_id().map(str::to_string) else {
        return;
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
            const s = window.getSelection(); \
            if (s) {{ s.removeAllRanges(); s.addRange(r); }} \
            const b = rectOf(r); \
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

fn move_caret(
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

fn click_at(chrome: &mut ChromeClient, sid: &str, x: i32, y: i32, button: &str) {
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

#[allow(clippy::too_many_arguments)]
fn handle_picker_key(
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
            state.live_search_active = false;
            if let Some(r) = state.suspended_reader.take() {
                state.overlay = Overlay::Reader(r);
            } else {
                state.overlay = Overlay::None;
            }
        }
        (KeyCode::Tab, false) => {
            if state.open_picker_new_tab.is_some() {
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
            state.overlay = Overlay::None;
            match selected {
                Some(PickerPayload::Tab(tid)) => {
                    if let Some(idx) = state.tabs.find_by_target(&tid) {
                        switch_to_tab(state, idx, chrome, term_size, scale, wt, layers, extra_out);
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
                Some(PickerPayload::Cookie { .. }) | None => {
                    state.live_search_active = false;
                    if let Some(mut r) = state.suspended_reader.take() {
                        if raw_query.is_empty() {
                            r.clear_search();
                        } else {
                            r.search_query = raw_query;
                            r.current_match_line = None;
                            state.set_notice("Pattern not found");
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

#[allow(clippy::too_many_arguments)]
fn handle_prompt_key(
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
fn submit_prompt(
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

#[allow(clippy::too_many_arguments)]
fn dispatch_action(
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
            state.caret_count = None;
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

fn open_url_from_picker(state: &mut AppState, chrome: &mut ChromeClient, raw: &str, new_tab: bool) {
    let sid = state.tabs.active_session_id().map(str::to_string);
    let url = keymap::normalize_url(raw);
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

struct SearchItemMeta<'a> {
    pct: u8,
    word: &'a str,
    heading: &'a str,
    para: &'a str,
    count: usize,
}

fn format_search_picker_item(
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
        active_marker: false,
        thumbnail: None,
        preview_text: Some(format!("{loc}\n\n{}", meta.para)),
    }
}

fn refresh_live_search_picker(state: &mut AppState, chrome: &mut ChromeClient) {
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

fn handle_paste(state: &mut AppState, chrome: &mut ChromeClient, text: &str) {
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

fn navigate_url(chrome: &mut ChromeClient, session_id: Option<&str>, url: &str, new_tab: bool) {
    if new_tab {
        let _ = chrome.send("Target.createTarget", json!({ "url": url }), None);
    } else if let Some(sid) = session_id {
        let _ = chrome.send("Page.navigate", json!({ "url": url }), Some(sid));
    }
}

const CHECK_ACTIVE_EDITABLE_JS: &str = r#"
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

const READ_ACTIVE_INPUT_JS: &str = r#"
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

fn write_active_input_js(value: &str) -> String {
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

fn run_window_find(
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

fn emit_osc52(out: &mut Vec<u8>, text: &str) {
    let b64 = base64::encode(text.as_bytes());
    out.extend_from_slice(format!("\x1b]52;c;{b64}\x1b\\").as_bytes());
}

#[allow(clippy::too_many_arguments)]
pub fn mouse_to_css(
    x: u16,
    y: u16,
    term_size: TermSize,
    row_offset: u16,
    vp_rows: u16,
    pixel_mouse: bool,
    scale: f64,
    zoom_pct: u16,
) -> Option<(i32, i32)> {
    let (cw, ch) = term_size.cell_px();
    let (px_x, px_y) = if pixel_mouse {
        (x.saturating_sub(1) as f64, y.saturating_sub(1) as f64)
    } else {
        (
            (x.saturating_sub(1) as f64 + 0.5) * (cw as f64),
            (y.saturating_sub(1) as f64 + 0.5) * (ch as f64),
        )
    };
    let top_px = (row_offset as f64) * (ch as f64);
    let bot_px = ((row_offset + vp_rows) as f64) * (ch as f64);
    if px_y < top_px || px_y >= bot_px {
        return None;
    }
    let factor = effective_scale(scale, zoom_pct);
    let css_x = (px_x / factor).round().max(0.0) as i32;
    let css_y = ((px_y - top_px) / factor).round().max(0.0) as i32;
    Some((css_x, css_y))
}

#[allow(clippy::too_many_arguments)]
fn dispatch_mouse(
    chrome: &mut ChromeClient,
    sid: &str,
    m: &MouseEvent,
    term_size: TermSize,
    row_offset: u16,
    vp_rows: u16,
    pixel_mouse: bool,
    scale: f64,
    zoom_pct: u16,
    click_tracker: &mut ClickTracker,
    last_mouse_css: &mut Option<(i32, i32)>,
) {
    let Some((x, y)) = mouse_to_css(
        m.x,
        m.y,
        term_size,
        row_offset,
        vp_rows,
        pixel_mouse,
        scale,
        zoom_pct,
    ) else {
        return;
    };
    *last_mouse_css = Some((x, y));
    let (kind, button, buttons, click_count) = match m.kind {
        MouseKind::Down(b) => (
            "mousePressed",
            mouse_button(b),
            mouse_button_mask(b),
            click_tracker.on_down(b, x, y, Instant::now()),
        ),
        MouseKind::Up(b) => ("mouseReleased", mouse_button(b), 0, click_tracker.on_up(b)),
        MouseKind::Move(btns) => {
            let btn = match btns {
                1 => "left",
                2 => "right",
                4 => "middle",
                _ => "none",
            };
            ("mouseMoved", btn, btns, 0)
        }
        _ => return,
    };
    let _ = chrome.send(
        "Input.dispatchMouseEvent",
        json!({
            "type": kind,
            "x": x,
            "y": y,
            "button": button,
            "buttons": buttons,
            "clickCount": click_count,
            "modifiers": chrome::cdp_modifiers(m.mods),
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

fn mouse_button_mask(b: u8) -> u8 {
    match b {
        1 => 4,
        2 => 2,
        _ => 1,
    }
}

fn trigger_reader(state: &mut AppState, chrome: &mut ChromeClient, text_mode: bool) {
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

fn draw_ui(terminal: &mut Terminal<AnsiBackend>, state: &mut AppState) {
    if let Overlay::Reader(ref mut r) = state.overlay {
        let _ = terminal.draw(|frame| {
            let area = frame.area();
            r.render(frame, area);
        });
        return;
    }
    if let (Some(ref mut r), Overlay::Picker(ref picker)) =
        (&mut state.suspended_reader, &state.overlay)
    {
        let _ = terminal.draw(|frame| {
            let area = frame.area();
            r.render(frame, area);
            picker.render(frame, area);
        });
        return;
    }

    let prompt_ref = match &state.overlay {
        Overlay::Prompt(p) => Some(p),
        _ => None,
    };
    let right_info = if let Some((ref msg, _)) = state.status_notice {
        msg.clone()
    } else if state.mode == Mode::Visual {
        if state.cursor.is_selecting() {
            format!("({}, {}) SELECT", state.cursor.x, state.cursor.y)
        } else {
            format!("({}, {})", state.cursor.x, state.cursor.y)
        }
    } else if state.mode == Mode::Caret {
        if state.caret_selecting {
            format!("({}, {}) SELECT", state.cursor.x, state.cursor.y)
        } else {
            format!("({}, {})", state.cursor.x, state.cursor.y)
        }
    } else {
        format!("{}%", state.scroll_pct)
    };
    let pending = if state.mode == Mode::Jump {
        if let Some(ref js) = state.jump {
            let kind = match js.dest {
                JumpDest::Link { new_tab: true } => "link+tab",
                JumpDest::Link { new_tab: false } => "link",
                _ => "jump",
            };
            format!("{kind}: {}_", js.query)
        } else {
            String::new()
        }
    } else {
        state.keymap.pending_display()
    };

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
        } else if let Some(hs) = state.jump.as_ref().and_then(|j| j.hints.as_ref()) {
            hints::render_hints(frame, area, hs);
        }

        if let Overlay::Picker(ref picker) = state.overlay {
            picker.render(frame, area);
        } else if let Overlay::Dialog(ref dlg) = state.overlay {
            dialog::render_dialog(frame, area, dlg);
        } else if let Overlay::ContextMenu(ref menu) = state.overlay {
            menu.render(frame, area);
        } else if matches!(state.overlay, Overlay::Help) {
            dialog::render_help(frame, area);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn render_decoded_frame(
    df: DecodedFrame,
    term_size: TermSize,
    row_offset: u16,
    vp_rows: u16,
    force_whole: bool,
    detect_scroll: bool,
    scroll_dy_hint: Option<i32>,
    layers: &mut Layers,
    local_tx: &mut LocalTransfer,
    out: &mut Vec<u8>,
) -> (&'static str, usize, f64) {
    let t_lay0 = Instant::now();
    let before_out = out.len();
    let fmt_str = if df.is_jpeg { "jpeg" } else { "png" };
    match df.payload {
        DecodedPayload::WholePng { png_bytes } => {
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
            let lay_ms = ms_f64(t_lay0.elapsed());
            if crate::trace::is_enabled() {
                crate::trace::log(
                    "frame_render",
                    json!({
                        "b64_len": df.b64_len,
                        "png_len": df.encoded_len,
                        "format": fmt_str,
                        "b64_ms": df.b64_ms,
                        "decode_ms": df.decode_ms,
                        "layers_ms": lay_ms,
                        "total_ms": ((df.b64_ms + df.decode_ms + lay_ms) * 100.0).round() / 100.0,
                        "mode": "whole_png",
                        "strips": 0,
                        "placed_count": 1,
                        "bytes_out": out.len().saturating_sub(before_out),
                    }),
                );
            }
            let (_, cell_h) = term_size.cell_px();
            (
                "whole_png",
                (term_size.width_px as usize) * (vp_rows as usize * cell_h as usize),
                lay_ms,
            )
        }
        DecodedPayload::Rgb {
            png_bytes,
            w,
            h,
            rgb,
        } => {
            let (cell_w, cell_h) = term_size.cell_px();
            let vp_height_px = (vp_rows as u32) * (cell_h as u32);
            let target_cells = if w < (term_size.width_px as u32).saturating_sub(cell_w as u32)
                || h < vp_height_px.saturating_sub(cell_h as u32)
            {
                Some((term_size.cols, vp_rows))
            } else {
                None
            };
            let stats = layers.update(
                &FrameView {
                    rgb: &rgb,
                    png_bytes: png_bytes.as_deref(),
                    w,
                    h,
                    cell_w,
                    cell_h,
                    row_offset,
                    force_whole,
                    detect_scroll,
                    diff_tolerance: if df.is_jpeg { 8 } else { 0 },
                    target_cells,
                    scroll_dy_hint,
                },
                local_tx,
                out,
            );
            let lay_ms = ms_f64(t_lay0.elapsed());
            if crate::trace::is_enabled() {
                crate::trace::log(
                    "frame_render",
                    json!({
                        "b64_len": df.b64_len,
                        "png_len": df.encoded_len,
                        "format": fmt_str,
                        "b64_ms": df.b64_ms,
                        "decode_ms": df.decode_ms,
                        "layers_ms": lay_ms,
                        "total_ms": ((df.b64_ms + df.decode_ms + lay_ms) * 100.0).round() / 100.0,
                        "w": w,
                        "h": h,
                        "scroll_dy_hint": scroll_dy_hint,
                        "mode": stats.mode,
                        "strips": stats.strips,
                        "placed_count": stats.placed_count,
                        "bytes_out": out.len().saturating_sub(before_out),
                    }),
                );
            }
            (stats.mode, stats.changed_px, lay_ms)
        }
    }
}

fn ms_f64(d: Duration) -> f64 {
    (d.as_secs_f64() * 1000.0 * 100.0).round() / 100.0
}

fn capture_dims(css_w: u32, css_h: u32, render_dpr: f64, max_w: u32, max_h: u32) -> (u32, u32) {
    let w = ((css_w as f64) * render_dpr).round().max(1.0) as u32;
    let h = ((css_h as f64) * render_dpr).round().max(1.0) as u32;
    (w.min(max_w.max(1)), h.min(max_h.max(1)))
}

fn start_screencast(
    chrome: &mut ChromeClient,
    sid: &str,
    term_size: TermSize,
    vp_rows: u16,
    layout_scale: f64,
    zoom_pct: u16,
    sc: &ScreencastController,
) -> Result<(), String> {
    let (_, cell_h) = term_size.cell_px();
    let vp_height_px = (vp_rows as u32) * (cell_h as u32);
    let (css_w, css_h) = zoomed_css_dims(term_size.width_px, vp_height_px, layout_scale, zoom_pct);
    let render_dpr = sc.render_dpr(layout_scale, zoom_pct);
    let (mw, mh) = capture_dims(
        css_w,
        css_h,
        render_dpr,
        term_size.width_px as u32,
        vp_height_px,
    );
    let every_nth = sc.every_nth_frame();
    // Ack any pending frames before stopping so Chromium cleanly restarts the capturer.
    chrome.flush_and_clear_acks();
    let _ = chrome.send("Page.stopScreencast", json!({}), Some(sid));
    let params = match sc.active {
        ActiveFormat::Png => json!({
            "format": "png",
            "maxWidth": mw,
            "maxHeight": mh,
            "everyNthFrame": every_nth,
        }),
        ActiveFormat::Jpeg => json!({
            "format": "jpeg",
            "quality": sc.quality,
            "maxWidth": mw,
            "maxHeight": mh,
            "everyNthFrame": every_nth,
        }),
    };
    if crate::trace::is_enabled() {
        crate::trace::log(
            "screencast_format",
            json!({
                "format": match sc.active { ActiveFormat::Png => "png", ActiveFormat::Jpeg => "jpeg" },
                "max_w": mw,
                "max_h": mh,
                "quality": sc.quality,
                "render_dpr": (render_dpr * 100.0).round() / 100.0,
                "every_nth_frame": every_nth,
                "tier": sc.tier,
            }),
        );
    }
    chrome.send("Page.startScreencast", params, Some(sid))?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn resize_viewport_zoomed(
    chrome: &mut ChromeClient,
    sid: &str,
    term_size: TermSize,
    vp_rows: u16,
    layout_scale: f64,
    zoom_pct: u16,
    sc: &ScreencastController,
    wt: &mut WindowTracker,
) -> Result<(), String> {
    let (_, cell_h) = term_size.cell_px();
    let vp_height_px = (vp_rows as u32) * (cell_h as u32);
    let (css_w, css_h) = zoomed_css_dims(term_size.width_px, vp_height_px, layout_scale, zoom_pct);
    let render_dpr = sc.render_dpr(layout_scale, zoom_pct);
    let (win_w, win_h) = wt.desired_window_bounds((css_w, css_h));
    if let Some(wid) = wt.window_id {
        let _ = chrome.send(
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
    chrome.send(
        "Emulation.setDeviceMetricsOverride",
        json!({
            "width": css_w,
            "height": css_h,
            "screenWidth": css_w,
            "screenHeight": css_h,
            "deviceScaleFactor": render_dpr,
            "mobile": false,
        }),
        Some(sid),
    )?;
    start_screencast(chrome, sid, term_size, vp_rows, layout_scale, zoom_pct, sc)?;
    Ok(())
}

fn open_context_menu(state: &mut AppState, payload: &str, term_size: TermSize, scale: f64) {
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

fn mouse_to_cell(x: u16, y: u16, term_size: TermSize, pixel_mouse: bool) -> (u16, u16) {
    if pixel_mouse {
        let (cw, ch) = term_size.cell_px();
        (
            x.saturating_sub(1) / cw.max(1),
            y.saturating_sub(1) / ch.max(1),
        )
    } else {
        (x.saturating_sub(1), y.saturating_sub(1))
    }
}

fn handle_context_menu_key(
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

fn handle_context_menu_mouse(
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

fn execute_context_menu_action(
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

fn handle_cookies_command(state: &mut AppState, chrome: &mut ChromeClient, arg: &str) {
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

fn extract_host(url: &str) -> Option<String> {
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

fn cookie_matches_domain(cookie_domain: &str, filter: &str) -> bool {
    let cd = cookie_domain.trim_start_matches('.').to_ascii_lowercase();
    let f = filter.trim_start_matches('.').to_ascii_lowercase();
    cd == f || cd.ends_with(&format!(".{f}")) || f.ends_with(&format!(".{cd}"))
}

fn handle_cookies_response(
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

fn handle_dialog_key(state: &mut AppState, key: &KeyEvent, chrome: &mut ChromeClient) {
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

fn send_stuck_probe(state: &mut AppState, chrome: &mut ChromeClient) {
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
    chrome: &mut ChromeClient,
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
    let _ = state.screencast.on_reset();
    reset_viewport_graphics(state, layers, term_size, scale, extra_out);
    if let Some(sid) = state.tabs.active_session_id() {
        let _ = resize_viewport_zoomed(
            chrome,
            sid,
            term_size,
            state.viewport_rows(term_size.rows),
            scale,
            new_zoom,
            &state.screencast,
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

    #[test]
    fn maps_mouse_coords_for_pixel_and_cell_modes() {
        let ts = TermSize {
            cols: 100,
            rows: 30,
            width_px: 1000,
            height_px: 600,
        };
        // Pixel mode: cell_h = 20, row_offset = 1 -> top bar is 0..20, bottom bar is 580..600.
        assert_eq!(mouse_to_css(201, 10, ts, 1, 28, true, 1.0, 100), None);
        assert_eq!(mouse_to_css(201, 590, ts, 1, 28, true, 1.0, 100), None);
        assert_eq!(
            mouse_to_css(201, 121, ts, 1, 28, true, 2.0, 100),
            Some((100, 50))
        );
        // Zoom 150% at scale 2.0 -> factor 3.0.
        assert_eq!(
            mouse_to_css(301, 111, ts, 1, 28, true, 2.0, 150),
            Some((100, 30))
        );
        // Cell mode: col 11 -> px_x = 10.5 * 10 = 105; row 3 -> px_y = 2.5 * 20 = 50 -> -20 = 30.
        assert_eq!(
            mouse_to_css(11, 3, ts, 1, 28, false, 1.0, 100),
            Some((105, 30))
        );
    }

    #[test]
    fn screencast_controller_adapts_with_hysteresis() {
        let mut sc = ScreencastController::new(ScreencastFormat::Auto, 75, RenderScale::Auto, 30);
        let t0 = Instant::now();
        assert_eq!(sc.active, ActiveFormat::Png);

        // Tiny fast deltas in Png mode never trigger burst downgrade.
        for i in 0..6 {
            let now = t0 + Duration::from_millis(i * 40);
            assert_eq!(
                sc.on_frame(50_000, 5.0, 2.0, false, 500, false, 2.0, 100, now),
                None
            );
        }
        assert_eq!(sc.active, ActiveFormat::Png);

        // One or two heavy frames do not switch yet.
        let t1 = t0 + Duration::from_millis(300);
        assert_eq!(
            sc.on_frame(600_000, 10.0, 4.0, false, 100_000, false, 2.0, 100, t1),
            None
        );
        assert_eq!(
            sc.on_frame(
                600_000,
                10.0,
                4.0,
                false,
                100_000,
                false,
                2.0,
                100,
                t1 + Duration::from_millis(40)
            ),
            None
        );
        assert_eq!(sc.active, ActiveFormat::Png);

        // Third consecutive heavy frame switches to Jpeg.
        let t_down = t1 + Duration::from_millis(80);
        assert_eq!(
            sc.on_frame(600_000, 10.0, 4.0, false, 100_000, false, 2.0, 100, t_down),
            Some(ScreencastAction::RestartScreencast)
        );
        assert_eq!(sc.active, ActiveFormat::Jpeg);

        // Idle upgrade blocked during 1.5s cooldown.
        assert_eq!(
            sc.maybe_idle_upgrade(t0, false, t_down + Duration::from_millis(1000)),
            None
        );

        // Active small animation blocks idle upgrade back to Png (prevents N100 PNG trap).
        let t_anim = t_down + Duration::from_secs(2);
        assert_eq!(
            sc.on_frame(60_000, 4.0, 2.0, false, 500, false, 2.0, 100, t_anim),
            None
        );
        assert_eq!(
            sc.maybe_idle_upgrade(t0, false, t_anim + Duration::from_millis(200)),
            None
        );

        // Once genuinely idle (>=500ms without non-noop changes), upgrades back to Png.
        assert_eq!(
            sc.maybe_idle_upgrade(t0, false, t_anim + Duration::from_millis(600)),
            Some(ActiveFormat::Png)
        );
        assert_eq!(sc.active, ActiveFormat::Png);

        // Small animation with heavy PNGs still downgrades to Jpeg (fixes N100 PNG trap).
        let t_png = t_anim + Duration::from_secs(1);
        assert_eq!(
            sc.on_frame(2_800_000, 45.0, 5.0, false, 500, false, 2.0, 100, t_png),
            None
        );
        assert_eq!(
            sc.on_frame(
                2_800_000,
                45.0,
                5.0,
                false,
                500,
                false,
                2.0,
                100,
                t_png + Duration::from_millis(100)
            ),
            None
        );
        assert_eq!(
            sc.on_frame(
                2_800_000,
                45.0,
                5.0,
                false,
                500,
                false,
                2.0,
                100,
                t_png + Duration::from_millis(200)
            ),
            Some(ScreencastAction::RestartScreencast)
        );
        assert_eq!(sc.active, ActiveFormat::Jpeg);

        // Fixed format never switches format.
        let mut fixed =
            ScreencastController::new(ScreencastFormat::Png, 75, RenderScale::Fixed(2.0), 30);
        for i in 0..4 {
            assert_eq!(
                fixed.on_frame(
                    900_000,
                    80.0,
                    10.0,
                    false,
                    100_000,
                    false,
                    2.0,
                    100,
                    t0 + Duration::from_millis(i * 100)
                ),
                None
            );
        }
        assert_eq!(fixed.active, ActiveFormat::Png);

        // Heavy streak decays if >2s elapsed between frames.
        let mut decay =
            ScreencastController::new(ScreencastFormat::Auto, 75, RenderScale::Auto, 30);
        assert_eq!(
            decay.on_frame(600_000, 10.0, 4.0, false, 100_000, false, 2.0, 100, t0),
            None
        );
        assert_eq!(
            decay.on_frame(
                600_000,
                10.0,
                4.0,
                false,
                100_000,
                false,
                2.0,
                100,
                t0 + Duration::from_millis(50)
            ),
            None
        );
        assert_eq!(
            decay.on_frame(
                600_000,
                10.0,
                4.0,
                false,
                100_000,
                false,
                2.0,
                100,
                t0 + Duration::from_secs(4)
            ),
            None
        );
        assert_eq!(decay.active, ActiveFormat::Png);
    }

    #[test]
    fn adaptive_render_dpr_tiers_and_duty_cycle_pacing() {
        let mut sc = ScreencastController::new(ScreencastFormat::Jpeg, 85, RenderScale::Auto, 30);
        let t0 = Instant::now();
        assert_eq!(sc.tier, 0);
        assert!((sc.render_dpr(2.0, 100) - 2.0).abs() < 1e-6);
        assert_eq!(sc.every_nth_frame(), 1);

        // Idle gaps (e.g. 300ms between ack and next paint) with fast client_ms
        // must NOT trigger false overload on fast machines.
        for i in 0..4 {
            let ack_t = t0 + Duration::from_millis(i * 400);
            let frame_t = ack_t + Duration::from_millis(300);
            sc.on_ack_sent(ack_t);
            sc.on_cdp_frame_arrived(frame_t);
            assert_eq!(
                sc.on_frame(100_000, 6.0, 2.0, false, 50_000, false, 2.0, 100, frame_t),
                None
            );
        }
        assert_eq!(sc.tier, 0);

        // 3 consecutive slow frames (client_ms >= 30ms) step down to tier 1 (0.75x = 1.5 DPR).
        let t_slow = t0 + Duration::from_secs(2);
        for i in 0..2 {
            assert_eq!(
                sc.on_frame(
                    400_000,
                    28.0,
                    10.0,
                    false,
                    50_000,
                    false,
                    2.0,
                    100,
                    t_slow + Duration::from_millis(i * 100)
                ),
                None
            );
        }
        assert_eq!(
            sc.on_frame(
                400_000,
                28.0,
                10.0,
                false,
                50_000,
                false,
                2.0,
                100,
                t_slow + Duration::from_millis(200)
            ),
            Some(ScreencastAction::UpdateMetricsAndScreencast)
        );
        assert_eq!(sc.tier, 1);
        assert!((sc.render_dpr(2.0, 100) - 1.5).abs() < 1e-6);
        // On a 1x display, auto render DPR never drops below 1.0 (keeps text crisp).
        assert!((sc.render_dpr(1.0, 100) - 1.0).abs() < 1e-6);

        // After 1.5s cooldown, 3 more slow frames step down to tier 2 (0.5x = 1.0 DPR, everyNthFrame=2).
        let t1 = t_slow + Duration::from_secs(2);
        for i in 0..2 {
            assert_eq!(
                sc.on_frame(
                    300_000,
                    28.0,
                    10.0,
                    false,
                    50_000,
                    false,
                    2.0,
                    100,
                    t1 + Duration::from_millis(i * 100)
                ),
                None
            );
        }
        assert_eq!(
            sc.on_frame(
                300_000,
                28.0,
                10.0,
                false,
                50_000,
                false,
                2.0,
                100,
                t1 + Duration::from_millis(200)
            ),
            Some(ScreencastAction::UpdateMetricsAndScreencast)
        );
        assert_eq!(sc.tier, 2);
        assert!((sc.render_dpr(2.0, 100) - 1.0).abs() < 1e-6);
        assert!((sc.render_dpr(1.0, 100) - 1.0).abs() < 1e-6);
        assert_eq!(sc.every_nth_frame(), 2);

        // On a 1x display, stepping down skips no-op tier 1 straight to tier 2 (everyNthFrame=2)
        // and restarts screencast without redundant setDeviceMetricsOverride.
        let mut sc_1x =
            ScreencastController::new(ScreencastFormat::Jpeg, 85, RenderScale::Auto, 30);
        for i in 0..2 {
            assert_eq!(
                sc_1x.on_frame(
                    300_000,
                    28.0,
                    10.0,
                    false,
                    50_000,
                    false,
                    1.0,
                    100,
                    t0 + Duration::from_millis(i * 100)
                ),
                None
            );
        }
        assert_eq!(
            sc_1x.on_frame(
                300_000,
                28.0,
                10.0,
                false,
                50_000,
                false,
                1.0,
                100,
                t0 + Duration::from_millis(200)
            ),
            Some(ScreencastAction::RestartScreencast)
        );
        assert_eq!(sc_1x.tier, 2);
        assert_eq!(sc_1x.every_nth_frame(), 2);
        assert!((sc_1x.render_dpr(1.0, 100) - 1.0).abs() < 1e-6);

        // Duty-cycle cooldown kicks in after slow frames, and overlay throttles ACKs.
        let (interval_active, cooldown_slow) = sc.ack_pacing(true, false, t1, t1, t1);
        assert_eq!(interval_active, Duration::from_secs_f64(1.0 / 30.0));
        assert!(cooldown_slow >= Duration::from_millis(20));

        let (interval_overlay, _) = sc.ack_pacing(true, true, t1, t1, t1);
        assert_eq!(interval_overlay, Duration::from_millis(400));

        // Fixed render_scale pins DPR and --max-fps caps active interval.
        let fixed =
            ScreencastController::new(ScreencastFormat::Jpeg, 85, RenderScale::Fixed(1.0), 10);
        assert!((fixed.render_dpr(2.0, 100) - 1.0).abs() < 1e-6);
        let (interval_10fps, cooldown_fast) = fixed.ack_pacing(true, false, t1, t1, t1);
        assert_eq!(interval_10fps, Duration::from_millis(100));
        assert_eq!(cooldown_fast, Duration::ZERO);
    }

    #[test]
    fn capture_dims_scales_by_render_dpr() {
        assert_eq!(capture_dims(1343, 1554, 2.0, 2686, 3108), (2686, 3108));
        assert_eq!(capture_dims(1343, 1554, 1.0, 2686, 3108), (1343, 1554));
        assert_eq!(capture_dims(1343, 1554, 1.5, 2686, 3108), (2015, 2331));
    }

    #[test]
    fn click_tracker_counts_double_and_triple_clicks() {
        let mut ct = ClickTracker::default();
        let t0 = Instant::now();
        assert_eq!(ct.on_down(0, 100, 200, t0), 1);
        assert_eq!(ct.on_up(0), 1);

        // Rapid second click within 5px -> double click.
        let t1 = t0 + Duration::from_millis(200);
        assert_eq!(ct.on_down(0, 102, 198, t1), 2);
        assert_eq!(ct.on_up(0), 2);

        // Rapid third click -> triple click.
        let t2 = t1 + Duration::from_millis(200);
        assert_eq!(ct.on_down(0, 101, 200, t2), 3);
        assert_eq!(ct.on_up(0), 3);

        // Fourth click cycles back to 1.
        let t3 = t2 + Duration::from_millis(200);
        assert_eq!(ct.on_down(0, 101, 200, t3), 1);

        // Slow click (>500ms) resets to 1.
        let t4 = t3 + Duration::from_millis(600);
        assert_eq!(ct.on_down(0, 101, 200, t4), 1);

        // Moved >5px resets to 1.
        let t5 = t4 + Duration::from_millis(100);
        assert_eq!(ct.on_down(0, 120, 200, t5), 1);

        // Different button resets to 1.
        let t6 = t5 + Duration::from_millis(100);
        assert_eq!(ct.on_down(2, 120, 200, t6), 1);
        assert_eq!(ct.on_up(2), 1);
    }

    #[test]
    fn effective_scale_and_zoomed_mouse_mapping() {
        assert!((effective_scale(1.0, 150) - 1.5).abs() < 1e-9);
        assert!((effective_scale(2.0, 50) - 1.0).abs() < 1e-9);
        let ts = TermSize {
            cols: 100,
            rows: 30,
            width_px: 1000,
            height_px: 600,
        };
        assert_eq!(
            mouse_to_css(151, 111, ts, 1, 28, true, 1.0, 150),
            Some((100, 60))
        );
        assert_eq!(
            mouse_to_css(101, 71, ts, 1, 28, true, 1.0, 50),
            Some((200, 100))
        );
    }
}
