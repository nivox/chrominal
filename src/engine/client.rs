use std::collections::VecDeque;
use std::env;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::cdp;
use super::chrome;
use crate::cli::DarkMode;
use crate::profile;

pub(crate) const BOOTSTRAP_HOOKS_JS: &str = include_str!("../js/bootstrap_hooks.js");

pub struct ChromeClient {
    writer: UnixStream,
    next_id: u64,
    received_any: bool,
    pub ack_queue: VecDeque<(String, i64)>,
    pending_rtts: VecDeque<(u64, Instant)>,
}

pub struct ChromeHostConfig<'a> {
    pub chrome_bin: &'a Path,
    pub profile_dir: &'a Path,
    pub scale: f64,
    pub no_autoplay: bool,
    pub chrome_args: &'a [String],
    pub clear_history_on_exit: bool,
}

impl ChromeClient {
    fn from_stream(stream: UnixStream) -> Result<(Self, UnixStream), String> {
        let reader = stream
            .try_clone()
            .map_err(|e| format!("failed to clone host socket: {e}"))?;
        Ok((
            Self {
                writer: stream,
                next_id: 1,
                received_any: false,
                ack_queue: VecDeque::new(),
                pending_rtts: VecDeque::new(),
            },
            reader,
        ))
    }

    pub fn connect_or_spawn(cfg: &ChromeHostConfig<'_>) -> Result<(Self, UnixStream), String> {
        profile::ensure_secure_dir(cfg.profile_dir)?;
        let sock_path = profile::socket_path(cfg.profile_dir);

        if let Ok(stream) = UnixStream::connect(&sock_path) {
            return Self::from_stream(stream);
        }

        let _start_lock = profile::acquire_start_lock(cfg.profile_dir)?;
        if let Ok(stream) = UnixStream::connect(&sock_path) {
            return Self::from_stream(stream);
        }

        let exe =
            env::current_exe().map_err(|e| format!("failed to resolve current binary: {e}"))?;
        let mut cmd = Command::new(exe);
        cmd.arg("--internal-chrome-host")
            .arg("--profile")
            .arg(cfg.profile_dir)
            .arg("--chrome")
            .arg(cfg.chrome_bin)
            .arg("--scale")
            .arg(cfg.scale.to_string());
        if cfg.no_autoplay {
            cmd.arg("--no-autoplay");
        }
        for arg in cfg.chrome_args {
            cmd.arg(format!("--chrome-arg={arg}"));
        }
        if !cfg.clear_history_on_exit {
            cmd.arg("--keep-history");
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }

        let mut host_child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn chrominal Chrome host: {e}"))?;

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(stream) = UnixStream::connect(&sock_path) {
                return Self::from_stream(stream);
            }
            if let Ok(Some(status)) = host_child.try_wait() {
                return Err(format!(
                    "chrominal Chrome host exited prematurely ({status})"
                ));
            }
            if Instant::now() >= deadline {
                return Err("timed out waiting for chrominal Chrome host socket".to_string());
            }
            thread::sleep(Duration::from_millis(15));
        }
    }

    pub fn mark_received(&mut self) {
        self.received_any = true;
    }

    pub fn received_any(&self) -> bool {
        self.received_any
    }

    pub fn send(
        &mut self,
        method: &str,
        params: Value,
        session_id: Option<&str>,
    ) -> Result<u64, String> {
        let id = self.next_id;
        self.next_id += 1;
        let mut msg = json!({
            "id": id,
            "method": method,
            "params": params,
        });
        if let Some(sid) = session_id {
            msg["sessionId"] = Value::String(sid.to_string());
        }
        if crate::trace::is_enabled() {
            crate::trace::log(
                "cdp_send",
                json!({ "id": id, "method": method, "session_id": session_id }),
            );
        }
        cdp::write_frame(&mut self.writer, &msg)?;
        if method != "Page.screencastFrameAck" {
            if self.pending_rtts.len() >= 32 {
                self.pending_rtts.pop_front();
            }
            self.pending_rtts.push_back((id, Instant::now()));
        }
        Ok(id)
    }

    pub fn take_rtt_ms(&mut self, id: u64) -> Option<f64> {
        let pos = self.pending_rtts.iter().position(|(rid, _)| *rid == id)?;
        let (_, sent_at) = self.pending_rtts.remove(pos)?;
        Some(sent_at.elapsed().as_secs_f64() * 1000.0)
    }

    pub fn flush_and_clear_acks(&mut self) {
        while let Some((sid, frame_id)) = self.ack_queue.pop_front() {
            let _ = self.send(
                "Page.screencastFrameAck",
                json!({ "sessionId": frame_id }),
                Some(&sid),
            );
        }
    }

    pub fn ack_one_for_session(&mut self, session_id: &str) -> Result<bool, String> {
        let Some((sid, frame_id)) = self.ack_queue.pop_front() else {
            return Ok(false);
        };
        let target_sid = if sid.is_empty() {
            session_id.to_string()
        } else {
            sid
        };
        self.send(
            "Page.screencastFrameAck",
            json!({ "sessionId": frame_id }),
            Some(&target_sid),
        )?;
        Ok(true)
    }

    pub fn install_page_hooks(&mut self, session_id: &str) -> Result<(), String> {
        self.send("Runtime.enable", json!({}), Some(session_id))?;
        self.send(
            "Emulation.setFocusEmulationEnabled",
            json!({ "enabled": true }),
            Some(session_id),
        )?;
        for name in [
            "__chrominal_copy",
            "__chrominal_focus",
            "__chrominal_notice",
            "__chrominal_contextmenu",
            "__chrominal_selection",
            "__chrominal_scroll",
        ] {
            self.send(
                "Runtime.addBinding",
                json!({ "name": name }),
                Some(session_id),
            )?;
        }
        self.send(
            "Page.setInterceptFileChooserDialog",
            json!({ "enabled": true }),
            Some(session_id),
        )?;
        self.send(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": BOOTSTRAP_HOOKS_JS }),
            Some(session_id),
        )?;
        Ok(())
    }

    pub fn apply_user_agent_override(
        &mut self,
        session_id: &str,
        raw_ua: &str,
    ) -> Result<(), String> {
        let params = build_user_agent_override_params(raw_ua);
        self.send("Emulation.setUserAgentOverride", params, Some(session_id))?;
        Ok(())
    }

    pub fn apply_dark_mode(&mut self, session_id: &str, mode: DarkMode) -> Result<(), String> {
        let features = match mode {
            DarkMode::Off => json!([]),
            DarkMode::Prefer | DarkMode::Force => {
                json!([{ "name": "prefers-color-scheme", "value": "dark" }])
            }
        };
        self.send(
            "Emulation.setEmulatedMedia",
            json!({ "features": features }),
            Some(session_id),
        )?;
        let auto_dark = matches!(mode, DarkMode::Force);
        self.send(
            "Emulation.setAutoDarkModeOverride",
            json!({ "enabled": auto_dark }),
            Some(session_id),
        )?;
        Ok(())
    }

    pub fn dispatch_key_event(
        &mut self,
        session_id: &str,
        key: &crate::term::input::KeyEvent,
    ) -> Result<(), String> {
        use crate::term::input::KeyCode;
        let mods = chrome::cdp_modifiers(key.mods);
        let (key_name, code_name, text, vk) = match key.code {
            KeyCode::Char(c) => {
                let s = c.to_string();
                let t = if !key.mods.ctrl && !key.mods.alt && !key.mods.super_key {
                    Some(s.clone())
                } else {
                    None
                };
                let (code, vk) = char_to_code_and_vk(c);
                (s, code, t, vk)
            }
            KeyCode::Enter => ("Enter".into(), "Enter".into(), Some("\r".into()), 13),
            KeyCode::Tab => ("Tab".into(), "Tab".into(), None, 9),
            KeyCode::Backspace => ("Backspace".into(), "Backspace".into(), None, 8),
            KeyCode::Delete => ("Delete".into(), "Delete".into(), None, 46),
            KeyCode::Esc => ("Escape".into(), "Escape".into(), None, 27),
            KeyCode::Up => ("ArrowUp".into(), "ArrowUp".into(), None, 38),
            KeyCode::Down => ("ArrowDown".into(), "ArrowDown".into(), None, 40),
            KeyCode::Left => ("ArrowLeft".into(), "ArrowLeft".into(), None, 37),
            KeyCode::Right => ("ArrowRight".into(), "ArrowRight".into(), None, 39),
            KeyCode::Home => ("Home".into(), "Home".into(), None, 36),
            KeyCode::End => ("End".into(), "End".into(), None, 35),
            KeyCode::PageUp => ("PageUp".into(), "PageUp".into(), None, 33),
            KeyCode::PageDown => ("PageDown".into(), "PageDown".into(), None, 34),
        };
        let mut down = json!({
            "type": "keyDown",
            "modifiers": mods,
            "key": key_name,
            "windowsVirtualKeyCode": vk,
        });
        if !code_name.is_empty() {
            down["code"] = Value::String(code_name.clone());
        }
        if let Some(t) = text {
            down["text"] = Value::String(t);
        }
        self.send("Input.dispatchKeyEvent", down, Some(session_id))?;
        let mut up = json!({
            "type": "keyUp",
            "modifiers": mods,
            "key": key_name,
            "windowsVirtualKeyCode": vk,
        });
        if !code_name.is_empty() {
            up["code"] = Value::String(code_name);
        }
        self.send("Input.dispatchKeyEvent", up, Some(session_id))?;
        Ok(())
    }

    pub fn shutdown(&mut self) {
        let _ = self.writer.shutdown(Shutdown::Both);
    }
}

fn char_to_code_and_vk(c: char) -> (String, u32) {
    match c {
        'a'..='z' | 'A'..='Z' => {
            let u = c.to_ascii_uppercase();
            (format!("Key{u}"), u as u32)
        }
        '0'..='9' => (format!("Digit{c}"), c as u32),
        ' ' => ("Space".into(), 32),
        '!' => ("Digit1".into(), b'1' as u32),
        '@' => ("Digit2".into(), b'2' as u32),
        '#' => ("Digit3".into(), b'3' as u32),
        '$' => ("Digit4".into(), b'4' as u32),
        '%' => ("Digit5".into(), b'5' as u32),
        '^' => ("Digit6".into(), b'6' as u32),
        '&' => ("Digit7".into(), b'7' as u32),
        '*' => ("Digit8".into(), b'8' as u32),
        '(' => ("Digit9".into(), b'9' as u32),
        ')' => ("Digit0".into(), b'0' as u32),
        ';' | ':' => ("Semicolon".into(), 186),
        '=' | '+' => ("Equal".into(), 187),
        ',' | '<' => ("Comma".into(), 188),
        '-' | '_' => ("Minus".into(), 189),
        '.' | '>' => ("Period".into(), 190),
        '/' | '?' => ("Slash".into(), 191),
        '`' | '~' => ("Backquote".into(), 192),
        '[' | '{' => ("BracketLeft".into(), 219),
        '\\' | '|' => ("Backslash".into(), 220),
        ']' | '}' => ("BracketRight".into(), 221),
        '\'' | '"' => ("Quote".into(), 222),
        _ => (String::new(), 0),
    }
}

fn build_user_agent_override_params(raw_ua: &str) -> Value {
    let ua = raw_ua.replace("HeadlessChrome", "Chrome");
    let full_ver = ua
        .split("Chrome/")
        .nth(1)
        .and_then(|s| s.split_whitespace().next())
        .filter(|s| !s.is_empty())
        .unwrap_or("134.0.0.0");
    let major = full_ver.split('.').next().unwrap_or("134");
    let (platform, platform_version) = if cfg!(target_os = "macos") || ua.contains("Macintosh") {
        ("macOS", "15.0.0")
    } else {
        ("Linux", "6.0.0")
    };
    let architecture = if cfg!(target_arch = "aarch64") {
        "arm"
    } else {
        "x86"
    };
    json!({
        "userAgent": ua,
        "platform": if platform == "macOS" { "MacIntel" } else { "Linux x86_64" },
        "userAgentMetadata": {
            "brands": [
                { "brand": "Not:A-Brand", "version": "24" },
                { "brand": "Chromium", "version": major },
                { "brand": "Google Chrome", "version": major }
            ],
            "fullVersionList": [
                { "brand": "Not:A-Brand", "version": "24.0.0.0" },
                { "brand": "Chromium", "version": full_ver },
                { "brand": "Google Chrome", "version": full_ver }
            ],
            "fullVersion": full_ver,
            "platform": platform,
            "platformVersion": platform_version,
            "architecture": architecture,
            "model": "",
            "mobile": false,
            "bitness": "64"
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_agent_override_strips_headless_and_sets_client_hints() {
        let raw = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/134.0.6998.89 Safari/537.36";
        let params = build_user_agent_override_params(raw);
        let ua = params["userAgent"].as_str().unwrap();
        assert!(!ua.contains("HeadlessChrome"));
        assert!(ua.contains("Chrome/134.0.6998.89"));
        assert_eq!(params["userAgentMetadata"]["fullVersion"], "134.0.6998.89");
        let brands = params["userAgentMetadata"]["brands"].as_array().unwrap();
        assert!(brands
            .iter()
            .any(|b| b["brand"] == "Google Chrome" && b["version"] == "134"));
        assert!(!brands.iter().any(|b| b["brand"] == "HeadlessChrome"));
    }
}
