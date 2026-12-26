use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::decoder::DecodedFrame;
use super::mouse::ClickTracker;
use super::perf::PerfStats;
use super::screencast::ScreencastController;
use crate::cli::{CliArgs, ClickBehavior};
use crate::config::Config;
use crate::hints::{self, HintSession};
use crate::input::commands::{AppContext, OverlayKind, ReaderSubMode};
use crate::input::keymap::{self, Keymap};
use crate::input::mode::{Mode, Overlay, SelectionMode};
use crate::tabs::TabManager;
use crate::term::cursor::PointerCursor;
use crate::term::graphics::TermColors;
use crate::term::input::TermEvent;
use crate::ui::reader::{ExtractedArticle, ReaderState};

pub(super) struct StuckProbe {
    pub(super) eval_id: u64,
    pub(super) sent_at: Instant,
    pub(super) session_id: String,
}

impl StuckProbe {
    pub(super) fn is_timed_out(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.sent_at) >= Duration::from_secs(5)
    }
}

pub(super) enum AppEvent {
    Term(TermEvent),
    Cdp(Value),
    CdpClosed,
    WriterIdle,
    FrameDecoded(DecodedFrame),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum JumpDest {
    Caret {
        selection: SelectionMode,
        extend_selection: bool,
    },
    Pointer,
    Link {
        new_tab: bool,
    },
}

pub(super) struct JumpSession {
    pub(super) dest: JumpDest,
    pub(super) return_mode: Mode,
    pub(super) query: String,
    pub(super) gen: u64,
    pub(super) candidates: Option<Vec<hints::JumpCandidate>>,
    pub(super) scroll_x: i32,
    pub(super) scroll_y: i32,
    pub(super) hints: Option<HintSession>,
}

impl JumpSession {
    pub(super) fn new(dest: JumpDest, return_mode: Mode) -> Self {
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

pub(super) enum CookieReqKind {
    Picker,
    ClearDomain(String),
}

pub(super) enum PendingEditor {
    Reader,
    Input { kind: String, value: String },
}

pub(super) enum EvalKind {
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
    OpenLinkNewTab { fallback_pos: (i32, i32) },
    StuckProbe,
}

pub(super) struct AppState {
    pub(super) mode: Mode,
    pub(super) overlay: Overlay,
    pub(super) keymap: Keymap,
    pub(super) tabs: TabManager,
    pub(super) hints: Option<HintSession>,
    pub(super) hint_overlay: hints::HintOverlay,
    pub(super) jump: Option<JumpSession>,
    pub(super) cursor: PointerCursor,
    pub(super) show_top_bar: bool,
    pub(super) show_perf_bar: bool,
    pub(super) force_whole: bool,
    pub(super) perf: PerfStats,
    pub(super) spinner_tick: usize,
    pub(super) zoom_pct: u16,
    pub(super) scroll_pct: u8,
    pub(super) status_notice: Option<(String, Instant)>,
    pub(super) last_search: String,
    pub(super) last_yank: Option<String>,
    pub(super) pending_clip_open: Option<(bool, Instant)>,
    pub(super) pending_attaches: HashMap<u64, String>,
    pub(super) pending_evals: HashMap<u64, EvalKind>,
    pub(super) pending_cookies: HashMap<u64, CookieReqKind>,
    pub(super) pending_window_req: Option<u64>,
    pub(super) pending_resize: Option<Instant>,
    pub(super) stuck_probe: Option<StuckProbe>,
    pub(super) initial_url: String,
    pub(super) new_tab_url: String,
    pub(super) start_page_url: String,
    pub(super) config: Config,
    pub(super) initial_navigated: bool,
    pub(super) user_agent: Option<String>,
    pub(super) frame_gen: u64,
    pub(super) ready_frame: Option<DecodedFrame>,
    pub(super) last_scroll_y: Option<i32>,
    pub(super) pending_scroll: (i32, i32),
    pub(super) click_tracker: ClickTracker,
    pub(super) last_mouse_css: Option<(i32, i32)>,
    pub(super) has_selection: bool,
    pub(super) caret_selection: SelectionMode,
    pub(super) caret_height: i32,
    pub(super) after_click: ClickBehavior,
    pub(super) hint_scale: f64,
    pub(super) term_colors: TermColors,
    pub(super) screencast: ScreencastController,
    pub(super) profile_dir: std::path::PathBuf,
    pub(super) open_picker_new_tab: Option<bool>,
    pub(super) command_picker_ctx: Option<AppContext>,
    pub(super) live_search_active: bool,
    pub(super) live_search_gen: u64,
    pub(super) launch_chrome_on_exit: bool,
    pub(super) reader_overlay_active: bool,
    pub(super) suspended_reader: Option<ReaderState>,
    pub(super) last_reader_article: Option<ExtractedArticle>,
    pub(super) pending_editor: Option<PendingEditor>,
    pub(super) last_cdp_frame_at: Instant,
    pub(super) pending_load_check: Option<Instant>,
    pub(super) ui_dirty: bool,
    pub(super) quit: bool,
}

impl AppState {
    pub(super) fn new(
        args: &CliArgs,
        profile_dir: std::path::PathBuf,
        start_page_url: String,
    ) -> Self {
        let config = args.config.clone();
        let new_tab_url = config
            .browser
            .homepage
            .as_deref()
            .map(|h| keymap::normalize_url_with(h, &config.browser.search_engine))
            .unwrap_or_else(|| start_page_url.clone());
        let initial_url = args.url.clone().unwrap_or_else(|| new_tab_url.clone());
        Self {
            mode: Mode::Normal,
            overlay: Overlay::None,
            keymap: Keymap::from_config(&config.keys).unwrap_or_else(|_| Keymap::defaults()),
            tabs: TabManager::new(),
            hints: None,
            hint_overlay: hints::HintOverlay::new(),
            jump: None,
            cursor: PointerCursor::new(),
            show_top_bar: config.display.top_bar,
            show_perf_bar: config.display.perf_bar,
            force_whole: config.display.whole_frame,
            perf: PerfStats::new(),
            spinner_tick: 0,
            zoom_pct: config.display.default_zoom,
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
            initial_url,
            new_tab_url,
            start_page_url,
            initial_navigated: false,
            user_agent: None,
            frame_gen: 0,
            ready_frame: None,
            last_scroll_y: None,
            pending_scroll: (0, 0),
            click_tracker: ClickTracker::default(),
            last_mouse_css: None,
            has_selection: false,
            caret_selection: SelectionMode::None,
            caret_height: 18,
            after_click: config.navigation.after_click,
            hint_scale: config.hints.scale,
            term_colors: TermColors::default(),
            screencast: ScreencastController::new(
                config.display.format,
                config.display.quality,
                config.display.render_scale,
                config.display.max_fps,
            ),
            config,
            profile_dir,
            open_picker_new_tab: None,
            command_picker_ctx: None,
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

    pub(super) fn context(&self) -> AppContext {
        let (overlay, reader_mode) = match &self.overlay {
            Overlay::None => (OverlayKind::None, None),
            Overlay::Prompt(_) => (OverlayKind::Prompt, None),
            Overlay::Picker(_) => (OverlayKind::Picker, None),
            Overlay::Dialog(_) => (OverlayKind::Dialog, None),
            Overlay::ContextMenu(_) => (OverlayKind::ContextMenu, None),
            Overlay::Reader(r) => {
                let rm = match r.mode {
                    crate::ui::reader::ReaderMode::Normal => ReaderSubMode::Normal,
                    crate::ui::reader::ReaderMode::Caret(_) => ReaderSubMode::Caret,
                    crate::ui::reader::ReaderMode::Jump(_) => ReaderSubMode::Jump,
                };
                (OverlayKind::Reader, Some(rm))
            }
            Overlay::Help(_) => (OverlayKind::Help, None),
        };
        AppContext {
            mode: self.mode,
            overlay,
            reader_mode,
            has_active_tab: self.tabs.active().is_some(),
            multiple_tabs: self.tabs.len() > 1,
            has_selection: self.has_selection,
            reader_overlay_active: self.reader_overlay_active,
            has_last_search: !self.last_search.is_empty(),
        }
    }

    pub(super) fn set_notice(&mut self, msg: impl Into<String>) {
        self.status_notice = Some((msg.into(), Instant::now() + Duration::from_secs(3)));
        self.ui_dirty = true;
    }

    pub(super) fn row_offset(&self) -> u16 {
        if self.show_top_bar {
            1
        } else {
            0
        }
    }

    pub(super) fn bottom_rows(&self) -> u16 {
        if self.show_perf_bar {
            2
        } else {
            1
        }
    }

    pub(super) fn viewport_rows(&self, total_rows: u16) -> u16 {
        total_rows
            .saturating_sub(self.bottom_rows() + self.row_offset())
            .max(1)
    }

    pub(super) fn active_url(&self) -> &str {
        self.tabs
            .active()
            .map(|t| t.url.as_str())
            .unwrap_or(&self.initial_url)
    }

    pub(super) fn active_title(&self) -> &str {
        self.tabs.active().map(|t| t.title.as_str()).unwrap_or("")
    }

    pub(super) fn active_loading(&self) -> bool {
        self.tabs.active().map(|t| t.loading).unwrap_or(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    pub(super) fn stuck_probe_times_out_after_5s() {
        let now = Instant::now();
        let probe = StuckProbe {
            eval_id: 1,
            sent_at: now - Duration::from_secs(6),
            session_id: "S1".into(),
        };
        assert!(probe.is_timed_out(now));
    }
}
