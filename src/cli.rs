use std::env;
use std::path::PathBuf;

use clap::error::ErrorKind;
use clap::{CommandFactory, Parser};
use serde::de::{self, Deserializer, Visitor};
use serde::Deserialize;

use crate::config::{self, Config, LayoutScale};

pub const DEFAULT_HINT_SCALE: f64 = 1.5;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreencastFormat {
    Auto,
    Png,
    Jpeg,
}

impl<'de> Deserialize<'de> for ScreencastFormat {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        parse_format(&s).map_err(de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RenderScale {
    Auto,
    Fixed(f64),
}

impl<'de> Deserialize<'de> for RenderScale {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RenderScaleVisitor;

        impl<'de> Visitor<'de> for RenderScaleVisitor {
            type Value = RenderScale;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("\"auto\" or a number between 0.25 and 4.0")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                parse_render_scale(v).map_err(E::custom)
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                self.visit_f64(v as f64)
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                self.visit_f64(v as f64)
            }

            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
                if !v.is_finite() || !(0.25..=4.0).contains(&v) {
                    return Err(E::custom(format!(
                        "--render-scale must be 'auto' or between 0.25 and 4.0: {v}"
                    )));
                }
                Ok(RenderScale::Fixed(v))
            }
        }

        deserializer.deserialize_any(RenderScaleVisitor)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickBehavior {
    Normal,
    Stay,
}

impl<'de> Deserialize<'de> for ClickBehavior {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        parse_after_click(&s).map_err(de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DarkMode {
    #[default]
    Off,
    Prefer,
    Force,
}

impl DarkMode {
    pub fn as_str(self) -> &'static str {
        match self {
            DarkMode::Off => "off",
            DarkMode::Prefer => "prefer",
            DarkMode::Force => "force",
        }
    }

    pub fn next(self) -> Self {
        match self {
            DarkMode::Off => DarkMode::Prefer,
            DarkMode::Prefer => DarkMode::Force,
            DarkMode::Force => DarkMode::Off,
        }
    }
}

impl<'de> Deserialize<'de> for DarkMode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        parse_dark_mode(&s).map_err(de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CliArgs {
    pub config: Config,
    pub url: Option<String>,
    pub show_help: bool,
    pub show_version: bool,
}

#[derive(Parser, Debug)]
#[command(
    name = "chrominal",
    version = VERSION,
    about = "A keyboard-first, Vim-style terminal web browser driven by external Chrome/Chromium via Kitty graphics"
)]
struct RawCli {
    /// Path to TOML configuration file (env: CHROMINAL_CONFIG)
    #[arg(long, value_name = "path", conflicts_with = "no_config")]
    config: Option<String>,

    /// Ignore config files and CHROMINAL_CONFIG
    #[arg(long, conflicts_with = "config")]
    no_config: bool,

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

    /// Mode after clicking in Pointer/Caret mode (default: normal; env: CHROMINAL_AFTER_CLICK)
    #[arg(long, value_name = "normal|stay", value_parser = parse_after_click)]
    after_click: Option<ClickBehavior>,

    /// Dark mode for web pages (default: off; env: CHROMINAL_DARK_MODE)
    #[arg(long, value_name = "off|prefer|force", value_parser = parse_dark_mode)]
    dark_mode: Option<DarkMode>,

    /// Require user gesture before media autoplay
    #[arg(long, overrides_with = "autoplay")]
    no_autoplay: bool,

    /// Allow media autoplay without a user gesture
    #[arg(long, overrides_with = "no_autoplay")]
    autoplay: bool,

    /// Start with the 1-row top bar hidden
    #[arg(long, overrides_with = "top_bar")]
    no_top_bar: bool,

    /// Start with the 1-row top bar visible
    #[arg(long, overrides_with = "no_top_bar")]
    top_bar: bool,

    /// Force whole-frame PNG rendering (env: CHROMINAL_TRANSFER=png)
    #[arg(long, overrides_with = "no_whole_frame")]
    whole_frame: bool,

    /// Use incremental Kitty layer rendering (overrides config / CHROMINAL_TRANSFER)
    #[arg(long, overrides_with = "whole_frame")]
    no_whole_frame: bool,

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

fn load_config_for_cli<F>(raw: &RawCli, env_lookup: &F) -> Result<Config, String>
where
    F: Fn(&str) -> Option<String>,
{
    if raw.no_config {
        return Ok(Config::default());
    }
    let home = env_lookup("HOME");
    let explicit = raw
        .config
        .clone()
        .or_else(|| env_lookup("CHROMINAL_CONFIG").filter(|s| !s.is_empty()));
    if let Some(raw_path) = explicit {
        let path: PathBuf = config::expand_tilde(&raw_path, home.as_deref());
        return config::load_from_path(&path);
    }
    if let Some(path) = config::default_config_path_with(env_lookup) {
        if path.exists() {
            return config::load_from_path(&path);
        }
    }
    Ok(Config::default())
}

fn override_opt<T, F, P>(
    target: &mut T,
    cli: Option<T>,
    env_lookup: &F,
    env_key: &str,
    parse: P,
) -> Result<(), String>
where
    F: Fn(&str) -> Option<String>,
    P: FnOnce(&str) -> Result<T, String>,
{
    if let Some(v) = cli {
        *target = v;
    } else if let Some(v) = env_opt(env_lookup, env_key, parse)? {
        *target = v;
    }
    Ok(())
}

fn apply_bool_overrides<F>(cfg: &mut Config, raw: &RawCli, env_lookup: &F)
where
    F: Fn(&str) -> Option<String>,
{
    if env_lookup("CHROMINAL_TRANSFER")
        .map(|v| v.eq_ignore_ascii_case("png"))
        .unwrap_or(false)
    {
        cfg.display.whole_frame = true;
    }
    if raw.whole_frame {
        cfg.display.whole_frame = true;
    } else if raw.no_whole_frame {
        cfg.display.whole_frame = false;
    }
    if raw.no_autoplay {
        cfg.browser.autoplay = false;
    } else if raw.autoplay {
        cfg.browser.autoplay = true;
    }
    if raw.no_top_bar {
        cfg.display.top_bar = false;
    } else if raw.top_bar {
        cfg.display.top_bar = true;
    }
}

fn apply_env_and_cli_overrides<F>(
    cfg: &mut Config,
    raw: &RawCli,
    env_lookup: &F,
) -> Result<(), String>
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(v) = raw
        .chrome
        .clone()
        .or_else(|| env_lookup("CHROMINAL_CHROME").filter(|s| !s.is_empty()))
    {
        cfg.browser.chrome = Some(v);
    }
    override_opt(
        &mut cfg.display.scale,
        raw.scale.map(LayoutScale::Fixed),
        env_lookup,
        "CHROMINAL_SCALE",
        |s| parse_scale(s).map(LayoutScale::Fixed),
    )?;
    override_opt(
        &mut cfg.display.render_scale,
        raw.render_scale,
        env_lookup,
        "CHROMINAL_RENDER_SCALE",
        parse_render_scale,
    )?;
    override_opt(
        &mut cfg.hints.scale,
        raw.hint_scale,
        env_lookup,
        "CHROMINAL_HINT_SCALE",
        parse_hint_scale,
    )?;
    override_opt(
        &mut cfg.display.format,
        raw.format,
        env_lookup,
        "CHROMINAL_FORMAT",
        parse_format,
    )?;
    override_opt(
        &mut cfg.display.quality,
        raw.quality,
        env_lookup,
        "CHROMINAL_QUALITY",
        parse_quality,
    )?;
    override_opt(
        &mut cfg.display.max_fps,
        raw.max_fps,
        env_lookup,
        "CHROMINAL_MAX_FPS",
        parse_max_fps,
    )?;
    override_opt(
        &mut cfg.navigation.after_click,
        raw.after_click,
        env_lookup,
        "CHROMINAL_AFTER_CLICK",
        parse_after_click,
    )?;
    override_opt(
        &mut cfg.display.dark_mode,
        raw.dark_mode,
        env_lookup,
        "CHROMINAL_DARK_MODE",
        parse_dark_mode,
    )?;
    apply_bool_overrides(cfg, raw, env_lookup);
    if let Some(v) = raw
        .trace
        .clone()
        .or_else(|| env_lookup("CHROMINAL_TRACE").filter(|s| !s.is_empty()))
    {
        cfg.debug.trace = Some(v);
    }
    Ok(())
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

    let mut config = load_config_for_cli(&raw, &env_lookup)?;
    apply_env_and_cli_overrides(&mut config, &raw, &env_lookup)?;
    let url = raw
        .url
        .map(|u| crate::input::keymap::normalize_url_with(&u, &config.browser.search_engine));

    Ok(CliArgs {
        config,
        url,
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

pub fn parse_dark_mode(raw: &str) -> Result<DarkMode, String> {
    match raw.to_ascii_lowercase().as_str() {
        "off" => Ok(DarkMode::Off),
        "prefer" => Ok(DarkMode::Prefer),
        "force" => Ok(DarkMode::Force),
        _ => Err(format!(
            "invalid --dark-mode value (expected off, prefer, or force): {raw}"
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
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn parse(args: &[&str], env: &[(&str, &str)]) -> Result<CliArgs, String> {
        let a: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        let map: HashMap<String, String> = env
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        parse_args(&a, |k| map.get(k).cloned())
    }

    fn temp_config_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("chrominal-cli-cfg-{name}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn defaults_and_env_overrides() {
        let cli = parse(&[], &[]).unwrap();
        assert_eq!(cli.url, None);
        assert_eq!(cli.config.display.scale, LayoutScale::Auto);
        assert_eq!(cli.config.display.render_scale, RenderScale::Auto);
        assert_eq!(cli.config.hints.scale, DEFAULT_HINT_SCALE);
        assert_eq!(cli.config.display.max_fps, 30);
        assert!(cli.config.display.top_bar);
        assert!(!cli.config.display.whole_frame);
        assert!(cli.config.browser.chrome.is_none());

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
        assert_eq!(
            cli.config.browser.chrome.as_deref(),
            Some("/usr/bin/chromium")
        );
        assert_eq!(cli.config.display.scale, LayoutScale::Fixed(1.5));
        assert_eq!(cli.config.display.render_scale, RenderScale::Fixed(1.0));
        assert_eq!(cli.config.hints.scale, 2.0);
        assert_eq!(cli.config.display.max_fps, 15);
        assert!(cli.config.display.whole_frame);
        assert_eq!(cli.url.as_deref(), Some("https://example.com"));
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
        assert_eq!(cli.config.browser.chrome.as_deref(), Some("/opt/chrome"));
        assert_eq!(cli.config.display.scale, LayoutScale::Fixed(2.5));
        assert_eq!(cli.config.display.render_scale, RenderScale::Fixed(1.0));
        assert_eq!(cli.config.hints.scale, 1.25);
        assert_eq!(cli.config.display.format, ScreencastFormat::Jpeg);
        assert_eq!(cli.config.display.quality, 80);
        assert_eq!(cli.config.display.max_fps, 12);
        assert!(!cli.config.browser.autoplay);
        assert!(!cli.config.display.top_bar);
        assert!(cli.config.display.whole_frame);
        assert_eq!(cli.url.as_deref(), Some("http://localhost:8080"));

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
                .config
                .display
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
    fn config_file_precedence_and_negatable_flags() {
        let dir = temp_config_dir("precedence");
        let cfg_dir = dir.join("chrominal");
        fs::create_dir_all(&cfg_dir).unwrap();
        let cfg_path = cfg_dir.join("config.toml");
        fs::write(
            &cfg_path,
            r#"
[browser]
chrome = "/from/config"
search_engine = "https://kagi.com/search?q={}"
autoplay = false
clear_history_on_exit = false

[display]
max_fps = 12
quality = 70
top_bar = false
whole_frame = true
"#,
        )
        .unwrap();

        // Loaded from XDG_CONFIG_HOME, overridden by env and CLI flags.
        let cli = parse(
            &[
                "--autoplay",
                "--top-bar",
                "--no-whole-frame",
                "--quality",
                "90",
                "rust toml",
            ],
            &[
                ("XDG_CONFIG_HOME", dir.to_str().unwrap()),
                ("CHROMINAL_MAX_FPS", "20"),
            ],
        )
        .unwrap();
        assert_eq!(cli.config.browser.chrome.as_deref(), Some("/from/config"));
        assert!(cli.config.browser.autoplay);
        assert!(!cli.config.browser.clear_history_on_exit);
        assert!(cli.config.display.top_bar);
        assert!(!cli.config.display.whole_frame);
        assert_eq!(cli.config.display.max_fps, 20);
        assert_eq!(cli.config.display.quality, 90);
        assert_eq!(
            cli.url.as_deref(),
            Some("https://kagi.com/search?q=rust+toml")
        );

        // --no-config ignores XDG_CONFIG_HOME and CHROMINAL_CONFIG.
        let cli_no_cfg = parse(
            &["--no-config"],
            &[("XDG_CONFIG_HOME", dir.to_str().unwrap())],
        )
        .unwrap();
        assert_eq!(cli_no_cfg.config, Config::default());

        // Explicit missing --config fails fast.
        assert!(parse(&["--config", "/nonexistent/chrominal.toml"], &[]).is_err());

        // Explicit CHROMINAL_CONFIG missing fails fast.
        assert!(parse(&[], &[("CHROMINAL_CONFIG", "/nonexistent/chrominal.toml")]).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn handles_help_version_and_double_dash() {
        assert!(parse(&["--help"], &[]).unwrap().show_help);
        assert!(parse(&["-h"], &[]).unwrap().show_help);
        assert!(parse(&["--version"], &[]).unwrap().show_version);
        assert!(parse(&["-V"], &[]).unwrap().show_version);
        assert_eq!(
            parse(&["--", "example.com"], &[]).unwrap().url.as_deref(),
            Some("https://example.com")
        );
        assert!(usage().contains("--render-scale"));
        assert!(usage().contains("--hint-scale"));
        assert!(usage().contains("--config"));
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
    fn parses_dark_mode_cli_and_env_overrides() {
        assert_eq!(
            parse(&[], &[]).unwrap().config.display.dark_mode,
            DarkMode::Off
        );
        assert_eq!(
            parse(&["--dark-mode", "off"], &[])
                .unwrap()
                .config
                .display
                .dark_mode,
            DarkMode::Off
        );
        assert_eq!(
            parse(&["--dark-mode", "prefer"], &[])
                .unwrap()
                .config
                .display
                .dark_mode,
            DarkMode::Prefer
        );
        assert_eq!(
            parse(&["--dark-mode", "force"], &[])
                .unwrap()
                .config
                .display
                .dark_mode,
            DarkMode::Force
        );
        assert!(parse(&["--dark-mode", "invalid"], &[]).is_err());

        assert_eq!(
            parse(&[], &[("CHROMINAL_DARK_MODE", "prefer")])
                .unwrap()
                .config
                .display
                .dark_mode,
            DarkMode::Prefer
        );
        // CLI overrides env.
        assert_eq!(
            parse(
                &["--dark-mode", "force"],
                &[("CHROMINAL_DARK_MODE", "prefer")],
            )
            .unwrap()
            .config
            .display
            .dark_mode,
            DarkMode::Force
        );
    }

    #[test]
    fn normalizes_cli_url_arguments() {
        assert_eq!(parse(&[], &[]).unwrap().url, None);
        assert_eq!(
            parse(&["example.com"], &[]).unwrap().url.as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            parse(&["example.com/docs"], &[]).unwrap().url.as_deref(),
            Some("https://example.com/docs")
        );
        assert_eq!(
            parse(&["localhost:8080"], &[]).unwrap().url.as_deref(),
            Some("http://localhost:8080")
        );
        assert_eq!(
            parse(&["https://example.com"], &[]).unwrap().url.as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            parse(&["rust ratatui"], &[]).unwrap().url.as_deref(),
            Some("https://duckduckgo.com/?q=rust+ratatui")
        );
    }
}
