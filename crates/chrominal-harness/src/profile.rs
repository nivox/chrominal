use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

fn default_xtversion() -> String {
    "kitty(0.35.0)".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TermProfile {
    pub name: String,
    pub cols: u16,
    pub rows: u16,
    pub cell_w: u16,
    pub cell_h: u16,
    #[serde(default = "default_true")]
    pub report_winsize_px: bool,
    #[serde(default = "default_true")]
    pub local_fs: bool,
    #[serde(default = "default_xtversion")]
    pub xtversion: String,
    #[serde(default)]
    pub scale: Option<f64>,
    #[serde(default)]
    pub render_scale: Option<String>,
    #[serde(default)]
    pub no_top_bar: bool,
    #[serde(default)]
    pub whole_frame: bool,
    #[serde(default)]
    pub pty_bps: u64,
    #[serde(default)]
    pub extra_args: Vec<String>,
}

impl TermProfile {
    pub fn cli_args(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(s) = self.scale {
            out.push("--scale".to_string());
            out.push(format!("{s}"));
        }
        if let Some(rs) = &self.render_scale {
            out.push("--render-scale".to_string());
            out.push(rs.clone());
        }
        if self.no_top_bar {
            out.push("--no-top-bar".to_string());
        }
        if self.whole_frame {
            out.push("--whole-frame".to_string());
        }
        out.extend(self.extra_args.iter().cloned());
        out
    }
}

pub fn all_builtin_profiles() -> Vec<TermProfile> {
    vec![
        TermProfile {
            name: "1x-standard".to_string(),
            cols: 100,
            rows: 30,
            cell_w: 8,
            cell_h: 16,
            report_winsize_px: true,
            local_fs: true,
            xtversion: default_xtversion(),
            scale: None,
            render_scale: None,
            no_top_bar: false,
            whole_frame: false,
            pty_bps: 0,
            extra_args: Vec::new(),
        },
        TermProfile {
            name: "1x-wide".to_string(),
            cols: 200,
            rows: 55,
            cell_w: 10,
            cell_h: 20,
            report_winsize_px: true,
            local_fs: true,
            xtversion: default_xtversion(),
            scale: None,
            render_scale: None,
            no_top_bar: false,
            whole_frame: false,
            pty_bps: 0,
            extra_args: Vec::new(),
        },
        TermProfile {
            name: "2x-retina".to_string(),
            cols: 120,
            rows: 36,
            cell_w: 16,
            cell_h: 32,
            report_winsize_px: true,
            local_fs: true,
            xtversion: default_xtversion(),
            scale: None,
            render_scale: None,
            no_top_bar: false,
            whole_frame: false,
            pty_bps: 0,
            extra_args: Vec::new(),
        },
        TermProfile {
            name: "2x-fractional".to_string(),
            cols: 135,
            rows: 38,
            cell_w: 15,
            cell_h: 31,
            report_winsize_px: true,
            local_fs: true,
            xtversion: default_xtversion(),
            scale: None,
            render_scale: None,
            no_top_bar: false,
            whole_frame: false,
            pty_bps: 0,
            extra_args: Vec::new(),
        },
        TermProfile {
            name: "narrow-pane".to_string(),
            cols: 60,
            rows: 24,
            cell_w: 9,
            cell_h: 18,
            report_winsize_px: true,
            local_fs: true,
            xtversion: default_xtversion(),
            scale: None,
            render_scale: None,
            no_top_bar: false,
            whole_frame: false,
            pty_bps: 0,
            extra_args: Vec::new(),
        },
        TermProfile {
            name: "zero-winsize-px".to_string(),
            cols: 100,
            rows: 30,
            cell_w: 8,
            cell_h: 16,
            report_winsize_px: false,
            local_fs: true,
            xtversion: default_xtversion(),
            scale: None,
            render_scale: None,
            no_top_bar: false,
            whole_frame: false,
            pty_bps: 0,
            extra_args: Vec::new(),
        },
        TermProfile {
            name: "ssh-inline".to_string(),
            cols: 120,
            rows: 36,
            cell_w: 10,
            cell_h: 20,
            report_winsize_px: true,
            local_fs: false,
            xtversion: default_xtversion(),
            scale: None,
            render_scale: None,
            no_top_bar: false,
            whole_frame: false,
            pty_bps: 0,
            extra_args: Vec::new(),
        },
    ]
}

pub fn builtin_profile(name: &str) -> Option<TermProfile> {
    all_builtin_profiles().into_iter().find(|p| p.name == name)
}
