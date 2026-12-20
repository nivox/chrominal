use std::env;

use clap::error::ErrorKind;
use clap::{CommandFactory, Parser};

pub const DEFAULT_URL: &str = "about:blank";
pub const DEFAULT_HINT_SCALE: f64 = 1.5;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreencastFormat {
    Auto,
    Png,
    Jpeg,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RenderScale {
    Auto,
    Fixed(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickBehavior {
    Normal,
    Stay,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CliArgs {
    pub chrome: Option<String>,
    pub scale: Option<f64>,
    pub render_scale: RenderScale,
    pub hint_scale: f64,
    pub format: ScreencastFormat,
    pub quality: u8,
    pub max_fps: u8,
    pub after_click: ClickBehavior,
    pub no_autoplay: bool,
    pub no_top_bar: bool,
    pub whole_frame: bool,
    pub trace: Option<String>,
    pub url: String,
    pub show_help: bool,
    pub show_version: bool,
}

impl Default for CliArgs {
    fn default() -> Self {
        Self {
            chrome: None,
            scale: None,
            render_scale: RenderScale::Auto,
            hint_scale: DEFAULT_HINT_SCALE,
            format: ScreencastFormat::Auto,
            quality: 85,
            max_fps: 30,
            after_click: ClickBehavior::Normal,
            no_autoplay: false,
            no_top_bar: false,
            whole_frame: false,
            trace: None,
            url: DEFAULT_URL.to_string(),
            show_help: false,
            show_version: false,
        }
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "chrominal",
    version = VERSION,
    about = "A keyboard-first, Vim-style terminal web browser driven by external Chrome/Chromium via Kitty graphics"
)]
struct RawCli {
    /// Path or binary name of system Chrome/Chromium (env: CHROMINAL_CHROME)
    #[arg(long, value_name = "path")]
    chrome: Option<String>,

    /// CSS layout scale factor (default: auto from terminal DPI; env: CHROMINAL_SCALE)
    #[arg(long, value_name = "f64", value_parser = parse_scale)]
    scale: Option<f64>,

    /// Chrome render DPR (default: auto; e.g. 1.0 to save CPU on HiDPI; env: CHROMINAL_RENDER_SCALE)
    #[arg(long, value_name = "auto|f64", value_parser = parse_render_scale)]
    render_scale: Option<RenderScale>,

    /// Hint badge and font scale factor (default: 1.5; env: CHROMINAL_HINT_SCALE)
    #[arg(long, value_name = "f64", value_parser = parse_hint_scale)]
    hint_scale: Option<f64>,

    /// Screencast image format (default: auto; env: CHROMINAL_FORMAT)
    #[arg(long, value_name = "auto|png|jpeg", value_parser = parse_format)]
    format: Option<ScreencastFormat>,

    /// JPEG screencast quality (default: 85; env: CHROMINAL_QUALITY)
    #[arg(long, value_name = "1-100", value_parser = parse_quality)]
    quality: Option<u8>,

    /// Maximum screencast frame rate (default: 30; env: CHROMINAL_MAX_FPS)
    #[arg(long, value_name = "1-60", value_parser = parse_max_fps)]
    max_fps: Option<u8>,

    /// Mode after clicking in Visual/Caret mode (default: normal; env: CHROMINAL_AFTER_CLICK)
    #[arg(long, value_name = "normal|stay", value_parser = parse_after_click)]
    after_click: Option<ClickBehavior>,

    /// Require user gesture before media autoplay
    #[arg(long)]
    no_autoplay: bool,

    /// Start with the 1-row top bar hidden
    #[arg(long)]
    no_top_bar: bool,

    /// Force whole-frame PNG rendering (env: CHROMINAL_TRANSFER=png)
    #[arg(long)]
    whole_frame: bool,

    /// Write JSONL observability trace (env: CHROMINAL_TRACE)
    #[arg(long, value_name = "path")]
    trace: Option<String>,

    /// Initial URL or search query
    #[arg(value_name = "URL")]
    url: Option<String>,
}

/// Infer default CSS layout scale purely from the terminal's reported cell pixel
/// dimensions (not the host OS, since the terminal may be on a remote client or
/// an external 1x monitor).
///
/// Typical 1x cells are ~7-11 x 14-23 px; 2x Retina/HiDPI cells are ~14-22 x 28-44 px.
pub fn resolve_default_scale(cell_w: u16, cell_h: u16) -> f64 {
    if cell_h >= 26 || cell_w >= 14 {
        2.0
    } else {
        1.0
    }
}

pub fn usage() -> String {
    RawCli::command().render_help().to_string()
}

pub fn parse_env() -> Result<CliArgs, String> {
    let args: Vec<String> = env::args().skip(1).collect();
    parse_args(&args, |key| env::var(key).ok())
}

fn env_opt<T, F, P>(env_lookup: &F, key: &str, parse: P) -> Result<Option<T>, String>
where
    F: Fn(&str) -> Option<String>,
    P: FnOnce(&str) -> Result<T, String>,
{
    match env_lookup(key).filter(|s| !s.is_empty()) {
        Some(raw) => Ok(Some(parse(&raw)?)),
        None => Ok(None),
    }
}

pub fn parse_args<F>(args: &[String], env_lookup: F) -> Result<CliArgs, String>
where
    F: Fn(&str) -> Option<String>,
{
    let raw = match RawCli::try_parse_from(
        std::iter::once("chrominal").chain(args.iter().map(String::as_str)),
    ) {
        Ok(parsed) => parsed,
        Err(err) => match err.kind() {
            ErrorKind::DisplayHelp => {
                return Ok(CliArgs {
                    show_help: true,
                    ..CliArgs::default()
                });
            }
            ErrorKind::DisplayVersion => {
                return Ok(CliArgs {
                    show_version: true,
                    ..CliArgs::default()
                });
            }
            _ => return Err(err.to_string()),
        },
    };

    let chrome = raw
        .chrome
        .or_else(|| env_lookup("CHROMINAL_CHROME").filter(|s| !s.is_empty()));
    let scale = match raw.scale {
        Some(v) => Some(v),
        None => env_opt(&env_lookup, "CHROMINAL_SCALE", parse_scale)?,
    };
    let render_scale = match raw.render_scale {
        Some(v) => v,
        None => env_opt(&env_lookup, "CHROMINAL_RENDER_SCALE", parse_render_scale)?
            .unwrap_or(RenderScale::Auto),
    };
    let hint_scale = match raw.hint_scale {
        Some(v) => v,
        None => env_opt(&env_lookup, "CHROMINAL_HINT_SCALE", parse_hint_scale)?
            .unwrap_or(DEFAULT_HINT_SCALE),
    };
    let format = match raw.format {
        Some(v) => v,
        None => env_opt(&env_lookup, "CHROMINAL_FORMAT", parse_format)?
            .unwrap_or(ScreencastFormat::Auto),
    };
    let quality = match raw.quality {
        Some(v) => v,
        None => env_opt(&env_lookup, "CHROMINAL_QUALITY", parse_quality)?.unwrap_or(85),
    };
    let max_fps = match raw.max_fps {
        Some(v) => v,
        None => env_opt(&env_lookup, "CHROMINAL_MAX_FPS", parse_max_fps)?.unwrap_or(30),
    };
    let after_click = match raw.after_click {
        Some(v) => v,
        None => env_opt(&env_lookup, "CHROMINAL_AFTER_CLICK", parse_after_click)?
            .unwrap_or(ClickBehavior::Normal),
    };
    let whole_frame = raw.whole_frame
        || env_lookup("CHROMINAL_TRANSFER")
            .map(|v| v.eq_ignore_ascii_case("png"))
            .unwrap_or(false);
    let trace = raw
        .trace
        .or_else(|| env_lookup("CHROMINAL_TRACE").filter(|s| !s.is_empty()));

    Ok(CliArgs {
        chrome,
        scale,
        render_scale,
        hint_scale,
        format,
        quality,
        max_fps,
        after_click,
        no_autoplay: raw.no_autoplay,
        no_top_bar: raw.no_top_bar,
        whole_frame,
        trace,
        url: raw
            .url
            .map(|u| crate::input::keymap::normalize_url(&u))
            .unwrap_or_else(|| DEFAULT_URL.to_string()),
        show_help: false,
        show_version: false,
    })
}

fn parse_format(raw: &str) -> Result<ScreencastFormat, String> {
    match raw.to_ascii_lowercase().as_str() {
        "auto" => Ok(ScreencastFormat::Auto),
        "png" => Ok(ScreencastFormat::Png),
        "jpeg" | "jpg" => Ok(ScreencastFormat::Jpeg),
        _ => Err(format!(
            "invalid --format value (expected auto, png, or jpeg): {raw}"
        )),
    }
}

fn parse_quality(raw: &str) -> Result<u8, String> {
    let val: u8 = raw
        .parse()
        .map_err(|_| format!("invalid --quality value: {raw}"))?;
    if !(1..=100).contains(&val) {
        return Err(format!("--quality must be between 1 and 100: {raw}"));
    }
    Ok(val)
}

fn parse_max_fps(raw: &str) -> Result<u8, String> {
    let val: u8 = raw
        .parse()
        .map_err(|_| format!("invalid --max-fps value: {raw}"))?;
    if !(1..=60).contains(&val) {
        return Err(format!("--max-fps must be between 1 and 60: {raw}"));
    }
    Ok(val)
}

fn parse_render_scale(raw: &str) -> Result<RenderScale, String> {
    if raw.eq_ignore_ascii_case("auto") {
        return Ok(RenderScale::Auto);
    }
    let val: f64 = raw
        .parse()
        .map_err(|_| format!("invalid --render-scale value: {raw}"))?;
    if !val.is_finite() || !(0.25..=4.0).contains(&val) {
        return Err(format!(
            "--render-scale must be 'auto' or between 0.25 and 4.0: {raw}"
        ));
    }
    Ok(RenderScale::Fixed(val))
}

fn parse_after_click(raw: &str) -> Result<ClickBehavior, String> {
    match raw.to_ascii_lowercase().as_str() {
        "normal" => Ok(ClickBehavior::Normal),
        "stay" => Ok(ClickBehavior::Stay),
        _ => Err(format!(
            "invalid --after-click value (expected normal or stay): {raw}"
        )),
    }
}

fn parse_hint_scale(raw: &str) -> Result<f64, String> {
    let val: f64 = raw
        .parse()
        .map_err(|_| format!("invalid --hint-scale value: {raw}"))?;
    if !val.is_finite() || !(0.5..=4.0).contains(&val) {
        return Err(format!("--hint-scale must be between 0.5 and 4.0: {raw}"));
    }
    Ok(val)
}

fn parse_scale(raw: &str) -> Result<f64, String> {
    let val: f64 = raw
        .parse()
        .map_err(|_| format!("invalid --scale value: {raw}"))?;
    if !val.is_finite() || val <= 0.0 {
        return Err(format!("--scale must be a positive finite number: {raw}"));
    }
    Ok(val)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn parse(args: &[&str], env: &[(&str, &str)]) -> Result<CliArgs, String> {
        let a: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        let map: HashMap<String, String> = env
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        parse_args(&a, |k| map.get(k).cloned())
    }

    #[test]
    fn defaults_and_env_overrides() {
        let cli = parse(&[], &[]).unwrap();
        assert_eq!(cli.url, DEFAULT_URL);
        assert_eq!(cli.scale, None);
        assert_eq!(cli.render_scale, RenderScale::Auto);
        assert_eq!(cli.hint_scale, DEFAULT_HINT_SCALE);
        assert_eq!(cli.max_fps, 30);
        assert!(!cli.no_top_bar);
        assert!(!cli.whole_frame);
        assert!(cli.chrome.is_none());

        let cli = parse(
            &["https://example.com"],
            &[
                ("CHROMINAL_CHROME", "/usr/bin/chromium"),
                ("CHROMINAL_SCALE", "1.5"),
                ("CHROMINAL_RENDER_SCALE", "1.0"),
                ("CHROMINAL_HINT_SCALE", "2.0"),
                ("CHROMINAL_MAX_FPS", "15"),
                ("CHROMINAL_TRANSFER", "png"),
            ],
        )
        .unwrap();
        assert_eq!(cli.chrome.as_deref(), Some("/usr/bin/chromium"));
        assert_eq!(cli.scale, Some(1.5));
        assert_eq!(cli.render_scale, RenderScale::Fixed(1.0));
        assert_eq!(cli.hint_scale, 2.0);
        assert_eq!(cli.max_fps, 15);
        assert!(cli.whole_frame);
        assert_eq!(cli.url, "https://example.com");
    }

    #[test]
    fn flags_override_env_and_reject_invalid() {
        let cli = parse(
            &[
                "--chrome",
                "/opt/chrome",
                "--scale=2.5",
                "--render-scale=1.0",
                "--hint-scale=1.25",
                "--format=jpeg",
                "--quality",
                "80",
                "--max-fps",
                "12",
                "--no-autoplay",
                "--no-top-bar",
                "--whole-frame",
                "http://localhost:8080",
            ],
            &[
                ("CHROMINAL_SCALE", "1.0"),
                ("CHROMINAL_HINT_SCALE", "2.0"),
                ("CHROMINAL_MAX_FPS", "30"),
            ],
        )
        .unwrap();
        assert_eq!(cli.chrome.as_deref(), Some("/opt/chrome"));
        assert_eq!(cli.scale, Some(2.5));
        assert_eq!(cli.render_scale, RenderScale::Fixed(1.0));
        assert_eq!(cli.hint_scale, 1.25);
        assert_eq!(cli.format, ScreencastFormat::Jpeg);
        assert_eq!(cli.quality, 80);
        assert_eq!(cli.max_fps, 12);
        assert!(cli.no_autoplay);
        assert!(cli.no_top_bar);
        assert!(cli.whole_frame);
        assert_eq!(cli.url, "http://localhost:8080");

        assert!(parse(&["--scale", "0"], &[]).is_err());
        assert!(parse(&["--scale", "-1"], &[]).is_err());
        assert!(parse(&["--scale", "nan"], &[]).is_err());
        assert!(parse(&["--render-scale", "0.1"], &[]).is_err());
        assert!(parse(&["--render-scale", "5.0"], &[]).is_err());
        assert!(parse(&["--render-scale", "bogus"], &[]).is_err());
        assert!(parse(&["--hint-scale", "0"], &[]).is_err());
        assert!(parse(&["--hint-scale", "0.4"], &[]).is_err());
        assert!(parse(&["--hint-scale", "4.1"], &[]).is_err());
        assert!(parse(&["--hint-scale", "nan"], &[]).is_err());
        assert!(parse(&["--hint-scale", "bogus"], &[]).is_err());
        assert_eq!(
            parse(&["--render-scale", "auto"], &[])
                .unwrap()
                .render_scale,
            RenderScale::Auto
        );
        assert!(parse(&["--max-fps", "0"], &[]).is_err());
        assert!(parse(&["--max-fps", "61"], &[]).is_err());
        assert!(parse(&["--format", "webp"], &[]).is_err());
        assert!(parse(&["--quality", "0"], &[]).is_err());
        assert!(parse(&["--quality", "101"], &[]).is_err());
        assert!(parse(&["--unknown"], &[]).is_err());
    }

    #[test]
    fn handles_help_version_and_double_dash() {
        assert!(parse(&["--help"], &[]).unwrap().show_help);
        assert!(parse(&["-h"], &[]).unwrap().show_help);
        assert!(parse(&["--version"], &[]).unwrap().show_version);
        assert!(parse(&["-V"], &[]).unwrap().show_version);
        assert_eq!(
            parse(&["--", "example.com"], &[]).unwrap().url,
            "https://example.com"
        );
        assert!(usage().contains("--render-scale"));
        assert!(usage().contains("--hint-scale"));
    }

    #[test]
    fn resolves_hidpi_scale_from_cell_dimensions() {
        assert_eq!(resolve_default_scale(17, 37), 2.0);
        assert_eq!(resolve_default_scale(14, 28), 2.0);
        assert_eq!(resolve_default_scale(13, 26), 2.0);
        assert_eq!(resolve_default_scale(9, 19), 1.0);
        assert_eq!(resolve_default_scale(8, 16), 1.0);
    }

    #[test]
    fn normalizes_cli_url_arguments() {
        assert_eq!(parse(&[], &[]).unwrap().url, "about:blank");
        assert_eq!(
            parse(&["example.com"], &[]).unwrap().url,
            "https://example.com"
        );
        assert_eq!(
            parse(&["example.com/docs"], &[]).unwrap().url,
            "https://example.com/docs"
        );
        assert_eq!(
            parse(&["localhost:8080"], &[]).unwrap().url,
            "http://localhost:8080"
        );
        assert_eq!(
            parse(&["https://example.com"], &[]).unwrap().url,
            "https://example.com"
        );
        assert_eq!(
            parse(&["rust ratatui"], &[]).unwrap().url,
            "https://duckduckgo.com/?q=rust+ratatui"
        );
    }
}
