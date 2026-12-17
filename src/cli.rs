use std::env;

pub const DEFAULT_URL: &str = "about:blank";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, PartialEq)]
pub struct CliArgs {
    pub chrome: Option<String>,
    pub scale: f64,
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
       --chrome <path>   Path or binary name of system Chrome/Chromium (env: CHROMINAL_CHROME)\n\
       --scale <f64>     Fixed device pixel ratio for Chrome screencast (env: CHROMINAL_SCALE)\n\
       --no-top-bar      Start with the 1-row top bar hidden\n\
       --whole-frame     Force whole-frame PNG rendering (env: CHROMINAL_TRANSFER=png)\n\
       --trace <path>    Write JSONL observability trace (env: CHROMINAL_TRACE)\n\
       -h, --help        Print this help message\n\
       -V, --version     Print version\n"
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
            "--no-top-bar" => no_top_bar = true,
            "--whole-frame" => whole_frame = true,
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
        no_top_bar,
        whole_frame,
        trace,
        url: url.unwrap_or_else(|| DEFAULT_URL.to_string()),
        show_help,
        show_version,
    })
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
                "--no-top-bar",
                "--whole-frame",
                "http://localhost:8080",
            ],
            &[("CHROMINAL_SCALE", "1.0")],
        )
        .unwrap();
        assert_eq!(cli.chrome.as_deref(), Some("/opt/chrome"));
        assert_eq!(cli.scale, 2.5);
        assert!(cli.no_top_bar);
        assert!(cli.whole_frame);
        assert_eq!(cli.url, "http://localhost:8080");

        assert!(parse(&["--scale", "0"], &[]).is_err());
        assert!(parse(&["--scale", "-1"], &[]).is_err());
        assert!(parse(&["--scale", "nan"], &[]).is_err());
        assert!(parse(&["--unknown"], &[]).is_err());
    }
}
