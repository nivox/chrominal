use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::hints::{ColorTargetSpec, HintAlignmentReport, HintAssertionConfig};
use crate::render::PixelDiff;
use crate::vterm::ScreenSnapshot;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatrixVariant {
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub cols: Option<u16>,
    #[serde(default)]
    pub rows: Option<u16>,
    #[serde(default)]
    pub cell_w: Option<u16>,
    #[serde(default)]
    pub cell_h: Option<u16>,
    #[serde(default)]
    pub report_winsize_px: Option<bool>,
    #[serde(default)]
    pub local_fs: Option<bool>,
    #[serde(default)]
    pub scale: Option<f64>,
    #[serde(default)]
    pub render_scale: Option<String>,
    #[serde(default)]
    pub no_top_bar: Option<bool>,
    #[serde(default)]
    pub whole_frame: Option<bool>,
    #[serde(default)]
    pub pty_bps: Option<u64>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub extra_args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioFile {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub fixture: Option<String>,
    #[serde(default)]
    pub fixture_dir: Option<String>,
    #[serde(default)]
    pub chrome: Option<String>,
    #[serde(default)]
    pub default_profile: Option<String>,
    #[serde(default)]
    pub matrix: Vec<MatrixVariant>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Step {
    Key {
        key: String,
    },
    Text {
        text: String,
    },
    Mouse {
        action: String,
        #[serde(default)]
        button: u8,
        x: u16,
        y: u16,
    },
    Paste {
        text: String,
    },
    Resize {
        cols: u16,
        rows: u16,
        cell_w: u16,
        cell_h: u16,
    },
    Sleep {
        ms: u64,
    },
    WaitImage {
        #[serde(default = "default_timeout_ms")]
        timeout_ms: u64,
    },
    WaitNextImage {
        #[serde(default = "default_timeout_ms")]
        timeout_ms: u64,
    },
    WaitFrame {
        #[serde(default = "default_timeout_ms")]
        timeout_ms: u64,
        #[serde(default)]
        after_seq: Option<u64>,
    },
    WaitIdle {
        #[serde(default = "default_quiet_ms")]
        quiet_ms: u64,
        #[serde(default = "default_timeout_ms")]
        timeout_ms: u64,
    },
    WaitText {
        needle: String,
        #[serde(default = "default_timeout_ms")]
        timeout_ms: u64,
    },
    WaitTextGone {
        needle: String,
        #[serde(default = "default_timeout_ms")]
        timeout_ms: u64,
    },
    Inspect {
        #[serde(default)]
        include_spans: bool,
    },
    Screenshot {
        #[serde(default)]
        name: Option<String>,
    },
    AssertText {
        #[serde(default)]
        contains: Option<String>,
        #[serde(default)]
        not_contains: Option<String>,
        #[serde(default)]
        row: Option<usize>,
    },
    AssertPlacements {
        #[serde(default)]
        min: Option<usize>,
        #[serde(default)]
        max: Option<usize>,
        #[serde(default)]
        check_z_contract: bool,
    },
    AssertHints {
        targets: Vec<ColorTargetSpec>,
        #[serde(default)]
        config: HintAssertionConfig,
        #[serde(default)]
        annotate_name: Option<String>,
    },
    AssertPixelDiff {
        #[serde(default)]
        min_ratio: Option<f64>,
        #[serde(default)]
        max_ratio: Option<f64>,
        #[serde(default = "default_diff_tol")]
        tolerance: u8,
    },
    AssertOsc52 {
        contains: String,
    },
    Mark {
        label: String,
    },
    Exit {
        #[serde(default = "default_exit_timeout_ms")]
        timeout_ms: u64,
        #[serde(default = "default_true")]
        expect_success: bool,
    },
}

impl Step {
    pub fn op_name(&self) -> &'static str {
        match self {
            Step::Key { .. } => "key",
            Step::Text { .. } => "text",
            Step::Mouse { .. } => "mouse",
            Step::Paste { .. } => "paste",
            Step::Resize { .. } => "resize",
            Step::Sleep { .. } => "sleep",
            Step::WaitImage { .. } => "wait_image",
            Step::WaitNextImage { .. } => "wait_next_image",
            Step::WaitFrame { .. } => "wait_frame",
            Step::WaitIdle { .. } => "wait_idle",
            Step::WaitText { .. } => "wait_text",
            Step::WaitTextGone { .. } => "wait_text_gone",
            Step::Inspect { .. } => "inspect",
            Step::Screenshot { .. } => "screenshot",
            Step::AssertText { .. } => "assert_text",
            Step::AssertPlacements { .. } => "assert_placements",
            Step::AssertHints { .. } => "assert_hints",
            Step::AssertPixelDiff { .. } => "assert_pixel_diff",
            Step::AssertOsc52 { .. } => "assert_osc52",
            Step::Mark { .. } => "mark",
            Step::Exit { .. } => "exit",
        }
    }
}

fn default_timeout_ms() -> u64 {
    10_000
}
fn default_exit_timeout_ms() -> u64 {
    10_000
}
fn default_quiet_ms() -> u64 {
    300
}
fn default_diff_tol() -> u8 {
    4
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepResult {
    pub ok: bool,
    pub step_index: usize,
    pub op: String,
    pub elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<ScreenSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint_report: Option<HintAlignmentReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pixel_diff: Option<PixelDiff>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screenshot_path: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trace_events: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub beacons: Vec<Value>,
}
