use std::env;

pub const DEFAULT_URL: &str = "about:blank";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreencastFormat {
    Auto,
    Png,
    Jpeg,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CliArgs {
    pub chrome: Option<String>,
    pub scale: f64,
    pub format: ScreencastFormat,
    pub quality: u8,
    pub no_autoplay: bool,
    pub no_top_bar: bool,
    pub whole_frame: bool,
    pub trace: Option<String>,
    pub url: String,
    pub show_help: bool,
    pub show_version: bool,
}

pub fn default_scale() -> f64 {
    if cfg!(target_os = "macos") {
        2.0
    } else {
        1.0
    }
}

pub fn usage() -> &'static str {
    "Usage: chrominal [OPTIONS] [URL]\n\
     \n\
     Options:\n\
       --chrome <path>       Path or binary name of system Chrome/Chromium (env: CHROMINAL_CHROME)\n\
       --scale <f64>         Fixed device pixel ratio for Chrome screencast (env: CHROMINAL_SCALE)\n\
       --format <auto|png|jpeg>  Screencast image format (default: auto; env: CHROMINAL_FORMAT)\n\
       --quality <1-100>     JPEG screencast quality (default: 85; env: CHROMINAL_QUALITY)\n\
       --no-autoplay         Require user gesture before media autoplay\n\
       --no-top-bar          Start with the 1-row top bar hidden\n\
       --whole-frame         Force whole-frame PNG rendering (env: CHROMINAL_TRANSFER=png)\n\
       --trace <path>        Write JSONL observability trace (env: CHROMINAL_TRACE)\n\
       -h, --help            Print this help message\n\
       -V, --version         Print version\n"
}

pub fn parse_env() -> Result<CliArgs, String> {
    let args: Vec<String> = env::args().skip(1).collect();
    parse_args(&args, |key| env::var(key).ok())
}

pub fn parse_args<F>(args: &[String], env_lookup: F) -> Result<CliArgs, String>
where
    F: Fn(&str) -> Option<String>,
{
    let mut chrome = env_lookup("CHROMINAL_CHROME").filter(|s| !s.is_empty());
    let mut scale = match env_lookup("CHROMINAL_SCALE").filter(|s| !s.is_empty()) {
        Some(raw) => parse_scale(&raw)?,
        None => default_scale(),
    };
    let mut format = match env_lookup("CHROMINAL_FORMAT").filter(|s| !s.is_empty()) {
        Some(raw) => parse_format(&raw)?,
        None => ScreencastFormat::Auto,
    };
    let mut quality = match env_lookup("CHROMINAL_QUALITY").filter(|s| !s.is_empty()) {
        Some(raw) => parse_quality(&raw)?,
        None => 85,
    };
    let mut no_autoplay = false;
    let mut no_top_bar = false;
    let mut whole_frame = env_lookup("CHROMINAL_TRANSFER")
        .map(|v| v.eq_ignore_ascii_case("png"))
        .unwrap_or(false);
    let mut trace = env_lookup("CHROMINAL_TRACE").filter(|s| !s.is_empty());
    let mut url: Option<String> = None;
    let mut show_help = false;
    let mut show_version = false;

    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            if let Some(rest) = args.get(i + 1) {
                if url.is_some() {
                    return Err(format!("unexpected extra argument: {rest}"));
                }
                url = Some(rest.clone());
                if i + 2 < args.len() {
                    return Err(format!("unexpected extra argument: {}", args[i + 2]));
                }
            }
            break;
        }
        match arg.as_str() {
            "-h" | "--help" => show_help = true,
            "-V" | "--version" => show_version = true,
            "--no-autoplay" => no_autoplay = true,
            "--no-top-bar" => no_top_bar = true,
            "--whole-frame" => whole_frame = true,
            "--format" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--format requires a value".to_string())?;
                format = parse_format(val)?;
            }
            "--quality" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--quality requires a value".to_string())?;
                quality = parse_quality(val)?;
            }
            "--chrome" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--chrome requires a value".to_string())?;
                chrome = Some(val.clone());
            }
            "--scale" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--scale requires a value".to_string())?;
                scale = parse_scale(val)?;
            }
            "--trace" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--trace requires a value".to_string())?;
                trace = Some(val.clone());
            }
            _ if arg.starts_with("--chrome=") => {
                chrome = Some(arg["--chrome=".len()..].to_string());
            }
            _ if arg.starts_with("--scale=") => {
                scale = parse_scale(&arg["--scale=".len()..])?;
            }
            _ if arg.starts_with("--format=") => {
                format = parse_format(&arg["--format=".len()..])?;
            }
            _ if arg.starts_with("--quality=") => {
                quality = parse_quality(&arg["--quality=".len()..])?;
            }
            _ if arg.starts_with("--trace=") => {
                trace = Some(arg["--trace=".len()..].to_string());
            }
            _ if arg.starts_with('-') => {
                return Err(format!("unknown option: {arg}"));
            }
            _ => {
                if url.is_some() {
                    return Err(format!("unexpected extra argument: {arg}"));
                }
                url = Some(arg.clone());
            }
        }
        i += 1;
    }

    Ok(CliArgs {
        chrome,
        scale,
        format,
        quality,
        no_autoplay,
        no_top_bar,
        whole_frame,
        trace,
        url: url
            .map(|u| crate::input::keymap::normalize_url(&u))
            .unwrap_or_else(|| DEFAULT_URL.to_string()),
        show_help,
        show_version,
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
        assert_eq!(cli.scale, default_scale());
        assert!(!cli.no_top_bar);
        assert!(!cli.whole_frame);
        assert!(cli.chrome.is_none());

        let cli = parse(
            &["https://example.com"],
            &[
                ("CHROMINAL_CHROME", "/usr/bin/chromium"),
                ("CHROMINAL_SCALE", "1.5"),
                ("CHROMINAL_TRANSFER", "png"),
            ],
        )
        .unwrap();
        assert_eq!(cli.chrome.as_deref(), Some("/usr/bin/chromium"));
        assert_eq!(cli.scale, 1.5);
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
                "--format=jpeg",
                "--quality",
                "80",
                "--no-autoplay",
                "--no-top-bar",
                "--whole-frame",
                "http://localhost:8080",
            ],
            &[("CHROMINAL_SCALE", "1.0")],
        )
        .unwrap();
        assert_eq!(cli.chrome.as_deref(), Some("/opt/chrome"));
        assert_eq!(cli.scale, 2.5);
        assert_eq!(cli.format, ScreencastFormat::Jpeg);
        assert_eq!(cli.quality, 80);
        assert!(cli.no_autoplay);
        assert!(cli.no_top_bar);
        assert!(cli.whole_frame);
        assert_eq!(cli.url, "http://localhost:8080");

        assert!(parse(&["--scale", "0"], &[]).is_err());
        assert!(parse(&["--scale", "-1"], &[]).is_err());
        assert!(parse(&["--scale", "nan"], &[]).is_err());
        assert!(parse(&["--format", "webp"], &[]).is_err());
        assert!(parse(&["--quality", "0"], &[]).is_err());
        assert!(parse(&["--quality", "101"], &[]).is_err());
        assert!(parse(&["--unknown"], &[]).is_err());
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
