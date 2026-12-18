use std::collections::{HashMap, VecDeque};
use std::env;
use std::fs;
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::cdp::{self, FrameDecoder};
use super::chrome::{self, ChromeProcess, BOOTSTRAP_HOOKS_JS};
use crate::profile;
use crate::term::tty;

pub type ClientId = u64;

pub struct ChromeClient {
    writer: UnixStream,
    next_id: u64,
    received_any: bool,
    pub ack_queue: VecDeque<(String, i64)>,
    pending_rtts: VecDeque<(u64, Instant)>,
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

    pub fn connect_or_spawn(
        chrome_bin: &Path,
        profile_dir: &Path,
        scale: f64,
        no_autoplay: bool,
    ) -> Result<(Self, UnixStream), String> {
        profile::ensure_secure_dir(profile_dir)?;
        let sock_path = profile::socket_path(profile_dir);

        if let Ok(stream) = UnixStream::connect(&sock_path) {
            return Self::from_stream(stream);
        }

        let _start_lock = profile::acquire_start_lock(profile_dir)?;
        if let Ok(stream) = UnixStream::connect(&sock_path) {
            return Self::from_stream(stream);
        }

        let exe =
            env::current_exe().map_err(|e| format!("failed to resolve current binary: {e}"))?;
        let mut cmd = Command::new(exe);
        cmd.arg("--internal-chrome-host")
            .arg("--profile")
            .arg(profile_dir)
            .arg("--chrome")
            .arg(chrome_bin)
            .arg("--scale")
            .arg(scale.to_string());
        if no_autoplay {
            cmd.arg("--no-autoplay");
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum ReqKind {
    Normal,
    GetTargets,
    CreateTarget,
    AttachToTarget { target_id: String },
}

#[derive(Debug, Clone)]
struct PendingReq {
    client_id: ClientId,
    client_req_id: u64,
    kind: ReqKind,
}

#[derive(Debug, PartialEq)]
enum MuxAction {
    ToChrome(Value),
    ToClient(ClientId, Value),
}

struct HostMux {
    next_chrome_id: u64,
    connected_clients: HashMap<ClientId, ()>,
    pending_reqs: HashMap<u64, PendingReq>,
    target_owner: HashMap<String, ClientId>,
    session_owner: HashMap<String, ClientId>,
    session_to_target: HashMap<String, String>,
    buffered_target_events: HashMap<String, Vec<Value>>,
    has_ever_had_client: bool,
}

impl HostMux {
    fn new() -> Self {
        Self {
            next_chrome_id: 1,
            connected_clients: HashMap::new(),
            pending_reqs: HashMap::new(),
            target_owner: HashMap::new(),
            session_owner: HashMap::new(),
            session_to_target: HashMap::new(),
            buffered_target_events: HashMap::new(),
            has_ever_had_client: false,
        }
    }

    fn alloc_chrome_id(&mut self) -> u64 {
        let id = self.next_chrome_id;
        self.next_chrome_id += 1;
        id
    }

    fn client_owns_any_target(&self, client_id: ClientId) -> bool {
        self.target_owner.values().any(|&owner| owner == client_id)
    }

    fn has_pending_create_target(&self) -> bool {
        self.pending_reqs
            .values()
            .any(|req| matches!(req.kind, ReqKind::CreateTarget))
    }

    fn on_client_connected(&mut self, client_id: ClientId) {
        self.connected_clients.insert(client_id, ());
        self.has_ever_had_client = true;
    }

    fn on_client_disconnected(&mut self, client_id: ClientId) -> Vec<MuxAction> {
        self.connected_clients.remove(&client_id);
        let owned_targets: Vec<String> = self
            .target_owner
            .iter()
            .filter(|&(_, &owner)| owner == client_id)
            .map(|(tid, _)| tid.clone())
            .collect();
        for tid in &owned_targets {
            self.target_owner.remove(tid);
        }
        self.session_owner
            .retain(|_, &mut owner| owner != client_id);
        self.session_to_target
            .retain(|sid, _| self.session_owner.contains_key(sid));

        if self.connected_clients.is_empty() {
            return Vec::new();
        }
        owned_targets
            .into_iter()
            .map(|tid| {
                let id = self.alloc_chrome_id();
                MuxAction::ToChrome(json!({
                    "id": id,
                    "method": "Target.closeTarget",
                    "params": { "targetId": tid },
                }))
            })
            .collect()
    }

    fn on_client_msg(&mut self, client_id: ClientId, mut msg: Value) -> Vec<MuxAction> {
        let client_req_id = msg.get("id").and_then(|v| v.as_u64());
        let method = msg
            .get("method")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        if matches!(
            method.as_str(),
            "Target.setDiscoverTargets" | "Browser.close"
        ) {
            if let Some(req_id) = client_req_id {
                return vec![MuxAction::ToClient(
                    client_id,
                    json!({ "id": req_id, "result": {} }),
                )];
            }
            return Vec::new();
        }

        let kind = match method.as_str() {
            "Target.getTargets" => ReqKind::GetTargets,
            "Target.createTarget" => {
                if !self.client_owns_any_target(client_id) {
                    if let Some(params) = msg.get_mut("params").and_then(|v| v.as_object_mut()) {
                        params
                            .entry("newWindow".to_string())
                            .or_insert_with(|| Value::Bool(true));
                    }
                }
                ReqKind::CreateTarget
            }
            "Target.attachToTarget" => {
                let target_id = msg
                    .pointer("/params/targetId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                ReqKind::AttachToTarget { target_id }
            }
            _ => ReqKind::Normal,
        };

        if let Some(req_id) = client_req_id {
            let chrome_id = self.alloc_chrome_id();
            msg["id"] = json!(chrome_id);
            self.pending_reqs.insert(
                chrome_id,
                PendingReq {
                    client_id,
                    client_req_id: req_id,
                    kind,
                },
            );
        }

        vec![MuxAction::ToChrome(msg)]
    }

    fn on_chrome_msg(&mut self, mut msg: Value) -> Vec<MuxAction> {
        if let Some(chrome_id) = msg.get("id").and_then(|v| v.as_u64()) {
            return self.handle_chrome_response(chrome_id, msg);
        }
        if let Some(sid) = msg.get("sessionId").and_then(|v| v.as_str()) {
            if let Some(&client_id) = self.session_owner.get(sid) {
                return vec![MuxAction::ToClient(client_id, msg)];
            }
            return Vec::new();
        }
        let method = msg
            .get("method")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        match method.as_str() {
            "Target.targetCreated" => self.handle_target_created(msg),
            "Target.targetInfoChanged" => self.handle_target_info_changed(msg),
            "Target.targetDestroyed" => self.handle_target_destroyed(msg),
            _ => {
                // Ignore global browser events without a session/target owner.
                let _ = &mut msg;
                Vec::new()
            }
        }
    }

    fn handle_chrome_response(&mut self, chrome_id: u64, mut msg: Value) -> Vec<MuxAction> {
        let Some(req) = self.pending_reqs.remove(&chrome_id) else {
            return Vec::new();
        };
        let client_connected = self.connected_clients.contains_key(&req.client_id);

        match req.kind {
            ReqKind::GetTargets => {
                if !client_connected {
                    return Vec::new();
                }
                let can_claim_unowned = !self.client_owns_any_target(req.client_id);
                if let Some(infos) = msg
                    .pointer_mut("/result/targetInfos")
                    .and_then(|v| v.as_array_mut())
                {
                    let mut filtered = Vec::with_capacity(infos.len());
                    for info in infos.drain(..) {
                        let is_page = info.get("type").and_then(|v| v.as_str()) == Some("page");
                        let tid = info
                            .get("targetId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        if !is_page || tid.is_empty() {
                            continue;
                        }
                        match self.target_owner.get(&tid).copied() {
                            Some(owner) if owner == req.client_id => filtered.push(info),
                            Some(_) => {}
                            None if can_claim_unowned => {
                                self.target_owner.insert(tid, req.client_id);
                                filtered.push(info);
                            }
                            None => {}
                        }
                    }
                    *infos = filtered;
                }
                msg["id"] = json!(req.client_req_id);
                vec![MuxAction::ToClient(req.client_id, msg)]
            }
            ReqKind::CreateTarget => {
                let tid = msg
                    .pointer("/result/targetId")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                if !client_connected {
                    if let Some(tid) = tid {
                        self.buffered_target_events.remove(&tid);
                        let id = self.alloc_chrome_id();
                        return vec![MuxAction::ToChrome(json!({
                            "id": id,
                            "method": "Target.closeTarget",
                            "params": { "targetId": tid },
                        }))];
                    }
                    return Vec::new();
                }
                msg["id"] = json!(req.client_req_id);
                let mut actions = vec![MuxAction::ToClient(req.client_id, msg)];
                if let Some(tid) = tid {
                    self.target_owner.insert(tid.clone(), req.client_id);
                    if let Some(buffered) = self.buffered_target_events.remove(&tid) {
                        for ev in buffered {
                            actions.push(MuxAction::ToClient(req.client_id, ev));
                        }
                    }
                }
                actions
            }
            ReqKind::AttachToTarget { target_id } => {
                if !client_connected {
                    return Vec::new();
                }
                if let Some(sid) = msg.pointer("/result/sessionId").and_then(|v| v.as_str()) {
                    self.session_owner.insert(sid.to_string(), req.client_id);
                    self.session_to_target.insert(sid.to_string(), target_id);
                }
                msg["id"] = json!(req.client_req_id);
                vec![MuxAction::ToClient(req.client_id, msg)]
            }
            ReqKind::Normal => {
                if !client_connected {
                    return Vec::new();
                }
                msg["id"] = json!(req.client_req_id);
                vec![MuxAction::ToClient(req.client_id, msg)]
            }
        }
    }

    fn handle_target_created(&mut self, msg: Value) -> Vec<MuxAction> {
        let Some(info) = msg.pointer("/params/targetInfo") else {
            return Vec::new();
        };
        if info.get("type").and_then(|v| v.as_str()) != Some("page") {
            return Vec::new();
        }
        let Some(tid) = info.get("targetId").and_then(|v| v.as_str()) else {
            return Vec::new();
        };

        if let Some(&owner) = self.target_owner.get(tid) {
            return vec![MuxAction::ToClient(owner, msg)];
        }
        if let Some(opener) = info.get("openerId").and_then(|v| v.as_str()) {
            if let Some(&owner) = self.target_owner.get(opener) {
                self.target_owner.insert(tid.to_string(), owner);
                return vec![MuxAction::ToClient(owner, msg)];
            }
        }
        if self.has_pending_create_target() {
            self.buffered_target_events
                .entry(tid.to_string())
                .or_default()
                .push(msg);
        }
        Vec::new()
    }

    fn handle_target_info_changed(&mut self, msg: Value) -> Vec<MuxAction> {
        let Some(tid) = msg
            .pointer("/params/targetInfo/targetId")
            .and_then(|v| v.as_str())
        else {
            return Vec::new();
        };
        if let Some(&owner) = self.target_owner.get(tid) {
            return vec![MuxAction::ToClient(owner, msg)];
        }
        if let Some(buf) = self.buffered_target_events.get_mut(tid) {
            buf.push(msg);
        }
        Vec::new()
    }

    fn handle_target_destroyed(&mut self, msg: Value) -> Vec<MuxAction> {
        let Some(tid) = msg.pointer("/params/targetId").and_then(|v| v.as_str()) else {
            return Vec::new();
        };
        self.buffered_target_events.remove(tid);
        self.session_to_target.retain(|sid, t| {
            if t == tid {
                self.session_owner.remove(sid);
                false
            } else {
                true
            }
        });
        if let Some(owner) = self.target_owner.remove(tid) {
            return vec![MuxAction::ToClient(owner, msg)];
        }
        Vec::new()
    }
}

enum HostEvent {
    ClientConnected {
        client_id: ClientId,
        writer: UnixStream,
    },
    ClientMsg {
        client_id: ClientId,
        msg: Value,
    },
    ClientDisconnected {
        client_id: ClientId,
    },
    ChromeMsg(Value),
    ChromeRawSessionEvent {
        session_id: String,
        raw_with_nul: Vec<u8>,
    },
    ChromeClosed,
}

struct HostArgs {
    profile_dir: PathBuf,
    chrome_bin: PathBuf,
    scale: f64,
    no_autoplay: bool,
}

fn parse_host_args(args: &[String]) -> Result<HostArgs, String> {
    let mut profile_dir: Option<PathBuf> = None;
    let mut chrome_bin: Option<PathBuf> = None;
    let mut scale: f64 = 1.0;
    let mut no_autoplay = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--profile" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--profile requires a value".to_string())?;
                profile_dir = Some(PathBuf::from(v));
            }
            "--chrome" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--chrome requires a value".to_string())?;
                chrome_bin = Some(PathBuf::from(v));
            }
            "--scale" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--scale requires a value".to_string())?;
                scale = v
                    .parse()
                    .map_err(|_| format!("invalid host --scale: {v}"))?;
            }
            "--no-autoplay" => no_autoplay = true,
            other => return Err(format!("unknown host option: {other}")),
        }
        i += 1;
    }

    Ok(HostArgs {
        profile_dir: profile_dir.ok_or_else(|| "missing --profile".to_string())?,
        chrome_bin: chrome_bin.ok_or_else(|| "missing --chrome".to_string())?,
        scale,
        no_autoplay,
    })
}

pub fn run_host_cli(args: &[String]) -> Result<(), String> {
    let cfg = parse_host_args(args)?;
    tty::install_signal_handlers();

    let _profile_guard = profile::prepare_profile(&cfg.profile_dir)?;
    let sock_path = profile::socket_path(&cfg.profile_dir);
    let _ = fs::remove_file(&sock_path);

    let listener = UnixListener::bind(&sock_path)
        .map_err(|e| format!("failed to bind {}: {e}", sock_path.display()))?;
    fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("failed to chmod {}: {e}", sock_path.display()))?;

    let (mut chrome, cdp_reader) = ChromeProcess::spawn(
        &cfg.chrome_bin,
        &cfg.profile_dir,
        cfg.scale,
        cfg.no_autoplay,
    )?;

    let (tx, rx) = mpsc::channel::<HostEvent>();
    spawn_chrome_reader(cdp_reader, tx.clone());
    spawn_accept_loop(listener, tx);

    let mut mux = HostMux::new();
    let init_id = mux.alloc_chrome_id();
    let _ = chrome.send_raw(&json!({
        "id": init_id,
        "method": "Target.setDiscoverTargets",
        "params": { "discover": true },
    }));

    let mut writers: HashMap<ClientId, UnixStream> = HashMap::new();
    let started_at = Instant::now();

    loop {
        if tty::exit_requested() {
            break;
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(ev) => {
                if handle_host_event(ev, &mut mux, &mut chrome, &mut writers) {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if !mux.has_ever_had_client && started_at.elapsed() >= Duration::from_secs(10) {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if mux.has_ever_had_client && writers.is_empty() {
            let _start_lock = profile::acquire_start_lock(&cfg.profile_dir);
            let mut reconnected = false;
            while let Ok(ev) = rx.try_recv() {
                if handle_host_event(ev, &mut mux, &mut chrome, &mut writers) {
                    reconnected = false;
                    break;
                }
                if !writers.is_empty() {
                    reconnected = true;
                }
            }
            if reconnected {
                continue;
            }
            chrome.shutdown();
            profile::cleanup_chrome_history(&cfg.profile_dir);
            let _ = fs::remove_file(&sock_path);
            return Ok(());
        }
    }

    chrome.shutdown();
    profile::cleanup_chrome_history(&cfg.profile_dir);
    let _ = fs::remove_file(&sock_path);
    Ok(())
}

fn handle_host_event(
    ev: HostEvent,
    mux: &mut HostMux,
    chrome: &mut ChromeProcess,
    writers: &mut HashMap<ClientId, UnixStream>,
) -> bool {
    match ev {
        HostEvent::ClientConnected { client_id, writer } => {
            mux.on_client_connected(client_id);
            writers.insert(client_id, writer);
            false
        }
        HostEvent::ClientMsg { client_id, msg } => {
            let actions = mux.on_client_msg(client_id, msg);
            dispatch_actions(actions, chrome, writers);
            false
        }
        HostEvent::ClientDisconnected { client_id } => {
            writers.remove(&client_id);
            let actions = mux.on_client_disconnected(client_id);
            dispatch_actions(actions, chrome, writers);
            false
        }
        HostEvent::ChromeMsg(msg) => {
            chrome.disarm_watchdog();
            let actions = mux.on_chrome_msg(msg);
            dispatch_actions(actions, chrome, writers);
            false
        }
        HostEvent::ChromeRawSessionEvent {
            session_id,
            raw_with_nul,
        } => {
            chrome.disarm_watchdog();
            if let Some(&client_id) = mux.session_owner.get(&session_id) {
                if let Some(writer) = writers.get_mut(&client_id) {
                    let _ = cdp::write_raw_frame(writer, &raw_with_nul);
                }
            }
            false
        }
        HostEvent::ChromeClosed => true,
    }
}

fn dispatch_actions(
    actions: Vec<MuxAction>,
    chrome: &mut ChromeProcess,
    writers: &mut HashMap<ClientId, UnixStream>,
) {
    for action in actions {
        match action {
            MuxAction::ToChrome(msg) => {
                let _ = chrome.send_raw(&msg);
            }
            MuxAction::ToClient(client_id, msg) => {
                if let Some(writer) = writers.get_mut(&client_id) {
                    let _ = cdp::write_frame(writer, &msg);
                }
            }
        }
    }
}

fn extract_screencast_session_id(raw: &[u8]) -> Option<String> {
    let head_len = raw.len().min(128);
    let head = &raw[..head_len];
    if !head
        .windows(b"\"method\":\"Page.screencastFrame\"".len())
        .any(|w| w == b"\"method\":\"Page.screencastFrame\"")
    {
        return None;
    }
    let needle = b"\"sessionId\":\"";
    // Chrome puts top-level sessionId near the start or end of the JSON object;
    // check the tail first so we never scan megabytes of base64 image data.
    let tail_start = raw.len().saturating_sub(512);
    for slice in [&raw[tail_start..], head] {
        if let Some(pos) = slice.windows(needle.len()).position(|w| w == needle) {
            let start = pos + needle.len();
            if let Some(rel_end) = slice[start..].iter().position(|&b| b == b'"') {
                if let Ok(sid) = std::str::from_utf8(&slice[start..start + rel_end]) {
                    if !sid.is_empty() {
                        return Some(sid.to_string());
                    }
                }
            }
        }
    }
    None
}

fn spawn_chrome_reader(mut reader: fs::File, tx: mpsc::Sender<HostEvent>) {
    thread::spawn(move || {
        let mut decoder = FrameDecoder::default();
        let mut buf = [0u8; 65536];
        loop {
            match cdp::read_next_chunk(&mut reader, &mut buf) {
                Ok(0) | Err(_) => {
                    let _ = tx.send(HostEvent::ChromeClosed);
                    break;
                }
                Ok(n) => {
                    for mut raw in decoder.push_raw(&buf[..n]) {
                        if let Some(session_id) = extract_screencast_session_id(&raw) {
                            raw.push(0);
                            if tx
                                .send(HostEvent::ChromeRawSessionEvent {
                                    session_id,
                                    raw_with_nul: raw,
                                })
                                .is_err()
                            {
                                return;
                            }
                            continue;
                        }
                        if let Ok(val) = serde_json::from_slice::<Value>(&raw) {
                            if tx.send(HostEvent::ChromeMsg(val)).is_err() {
                                return;
                            }
                        }
                    }
                }
            }
        }
    });
}

fn spawn_accept_loop(listener: UnixListener, tx: mpsc::Sender<HostEvent>) {
    thread::spawn(move || {
        let mut next_client_id: ClientId = 1;
        for stream in listener.incoming() {
            let Ok(stream) = stream else {
                break;
            };
            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
            let Ok(reader) = stream.try_clone() else {
                continue;
            };
            let client_id = next_client_id;
            next_client_id += 1;
            if tx
                .send(HostEvent::ClientConnected {
                    client_id,
                    writer: stream,
                })
                .is_err()
            {
                break;
            }
            spawn_client_reader(client_id, reader, tx.clone());
        }
    });
}

fn spawn_client_reader(client_id: ClientId, mut reader: UnixStream, tx: mpsc::Sender<HostEvent>) {
    thread::spawn(move || {
        let mut decoder = FrameDecoder::default();
        let mut buf = [0u8; 16384];
        loop {
            match cdp::read_next_chunk(&mut reader, &mut buf) {
                Ok(0) | Err(_) => {
                    let _ = tx.send(HostEvent::ClientDisconnected { client_id });
                    break;
                }
                Ok(n) => {
                    for val in decoder.push(&buf[..n]).into_iter().flatten() {
                        if tx
                            .send(HostEvent::ClientMsg {
                                client_id,
                                msg: val,
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_ids_and_intercepts_discover_and_browser_close() {
        let mut mux = HostMux::new();
        mux.on_client_connected(1);
        mux.on_client_connected(2);

        let a1 = mux.on_client_msg(
            1,
            json!({ "id": 10, "method": "Target.setDiscoverTargets", "params": { "discover": true } }),
        );
        assert_eq!(
            a1,
            vec![MuxAction::ToClient(1, json!({ "id": 10, "result": {} }))]
        );

        let a2 = mux.on_client_msg(
            2,
            json!({ "id": 5, "method": "Browser.close", "params": {} }),
        );
        assert_eq!(
            a2,
            vec![MuxAction::ToClient(2, json!({ "id": 5, "result": {} }))]
        );

        let fwd = mux.on_client_msg(
            1,
            json!({ "id": 7, "method": "Browser.getVersion", "params": {} }),
        );
        assert_eq!(fwd.len(), 1);
        let MuxAction::ToChrome(sent) = &fwd[0] else {
            panic!("expected ToChrome");
        };
        let chrome_id = sent["id"].as_u64().unwrap();
        assert_ne!(chrome_id, 7);

        let back = mux.on_chrome_msg(json!({ "id": chrome_id, "result": { "product": "Chrome" } }));
        assert_eq!(
            back,
            vec![MuxAction::ToClient(
                1,
                json!({ "id": 7, "result": { "product": "Chrome" } })
            )]
        );
    }

    #[test]
    fn get_targets_claims_initial_for_first_client_and_isolates_second() {
        let mut mux = HostMux::new();
        mux.on_client_connected(1);
        mux.on_client_connected(2);

        let fwd1 = mux.on_client_msg(
            1,
            json!({ "id": 1, "method": "Target.getTargets", "params": {} }),
        );
        let MuxAction::ToChrome(sent1) = &fwd1[0] else {
            panic!("expected ToChrome");
        };
        let cid1 = sent1["id"].as_u64().unwrap();
        let rep1 = mux.on_chrome_msg(json!({
            "id": cid1,
            "result": {
                "targetInfos": [{ "targetId": "T1", "type": "page", "url": "about:blank", "title": "" }]
            }
        }));
        assert_eq!(rep1.len(), 1);
        let MuxAction::ToClient(1, msg1) = &rep1[0] else {
            panic!("expected ToClient(1)");
        };
        assert_eq!(msg1["result"]["targetInfos"].as_array().unwrap().len(), 1);

        let fwd2 = mux.on_client_msg(
            2,
            json!({ "id": 1, "method": "Target.getTargets", "params": {} }),
        );
        let MuxAction::ToChrome(sent2) = &fwd2[0] else {
            panic!("expected ToChrome");
        };
        let cid2 = sent2["id"].as_u64().unwrap();
        let rep2 = mux.on_chrome_msg(json!({
            "id": cid2,
            "result": {
                "targetInfos": [{ "targetId": "T1", "type": "page", "url": "about:blank", "title": "" }]
            }
        }));
        let MuxAction::ToClient(2, msg2) = &rep2[0] else {
            panic!("expected ToClient(2)");
        };
        assert!(msg2["result"]["targetInfos"].as_array().unwrap().is_empty());
    }

    #[test]
    fn create_target_injects_new_window_and_buffers_early_target_created() {
        let mut mux = HostMux::new();
        mux.on_client_connected(1);
        mux.on_client_connected(2);

        let fwd = mux.on_client_msg(
            2,
            json!({ "id": 3, "method": "Target.createTarget", "params": { "url": "https://example.com" } }),
        );
        let MuxAction::ToChrome(sent) = &fwd[0] else {
            panic!("expected ToChrome");
        };
        assert_eq!(sent["params"]["newWindow"], json!(true));
        let chrome_id = sent["id"].as_u64().unwrap();

        // Chrome emits Target.targetCreated BEFORE Target.createTarget response.
        let early = mux.on_chrome_msg(json!({
            "method": "Target.targetCreated",
            "params": {
                "targetInfo": { "targetId": "T2", "type": "page", "url": "https://example.com", "title": "" }
            }
        }));
        assert!(early.is_empty());

        let rep = mux.on_chrome_msg(json!({
            "id": chrome_id,
            "result": { "targetId": "T2" }
        }));
        assert_eq!(rep.len(), 2);
        assert!(matches!(&rep[0], MuxAction::ToClient(2, v) if v["id"] == 3));
        assert!(
            matches!(&rep[1], MuxAction::ToClient(2, v) if v["method"] == "Target.targetCreated")
        );
    }

    #[test]
    fn routes_popups_by_opener_sessions_by_owner_and_closes_on_disconnect() {
        let mut mux = HostMux::new();
        mux.on_client_connected(1);
        mux.on_client_connected(2);
        mux.target_owner.insert("T1".to_string(), 1);
        mux.target_owner.insert("T2".to_string(), 2);

        // Popup opened by T1 routes only to client 1.
        let popup = mux.on_chrome_msg(json!({
            "method": "Target.targetCreated",
            "params": {
                "targetInfo": { "targetId": "T3", "type": "page", "openerId": "T1", "url": "", "title": "" }
            }
        }));
        assert_eq!(popup.len(), 1);
        assert!(matches!(&popup[0], MuxAction::ToClient(1, _)));

        // Attach to T2 for client 2 and verify session event routing.
        let attach = mux.on_client_msg(
            2,
            json!({ "id": 9, "method": "Target.attachToTarget", "params": { "targetId": "T2", "flatten": true } }),
        );
        let MuxAction::ToChrome(sent) = &attach[0] else {
            panic!("expected ToChrome");
        };
        let _ = mux.on_chrome_msg(json!({
            "id": sent["id"],
            "result": { "sessionId": "S2" }
        }));
        let ev = mux.on_chrome_msg(json!({
            "method": "Page.loadEventFired",
            "sessionId": "S2",
            "params": {}
        }));
        assert_eq!(ev.len(), 1);
        assert!(matches!(&ev[0], MuxAction::ToClient(2, _)));

        // Disconnecting client 1 closes T1 and T3, leaving T2 intact.
        let disc = mux.on_client_disconnected(1);
        assert_eq!(disc.len(), 2);
        assert!(disc
            .iter()
            .all(|a| matches!(a, MuxAction::ToChrome(v) if v["method"] == "Target.closeTarget")));
        assert_eq!(mux.target_owner.get("T2"), Some(&2));
    }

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

    #[test]
    fn char_to_code_and_vk_avoids_navigation_vk_collisions() {
        // '.' is ASCII 46, which collides with VK_DELETE if sent raw.
        assert_eq!(char_to_code_and_vk('.'), ("Period".into(), 190));
        assert_eq!(char_to_code_and_vk(','), ("Comma".into(), 188));
        assert_eq!(char_to_code_and_vk('-'), ("Minus".into(), 189));
        // Punctuation in ASCII 33..40 must not collide with PageUp/PageDown/End/Home/Arrows.
        for ch in ['!', '"', '#', '$', '%', '&', '\'', '('] {
            let (_, vk) = char_to_code_and_vk(ch);
            assert!(
                !(33..=40).contains(&vk) && vk != 45 && vk != 46,
                "char '{ch}' collided with control VK {vk}"
            );
        }
        assert_eq!(char_to_code_and_vk('a'), ("KeyA".into(), 65));
        assert_eq!(char_to_code_and_vk('@'), ("Digit2".into(), 50));
        assert_eq!(char_to_code_and_vk('é'), (String::new(), 0));
    }
}
