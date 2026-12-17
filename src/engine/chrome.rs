use std::collections::VecDeque;
use std::env;
use std::fs::File;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Condvar, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::cdp::{self, CdpPipePair};

const BOOTSTRAP_HOOKS_JS: &str = r#"
(() => {
  if (window.__chrominalHooksInstalled) return;
  window.__chrominalHooksInstalled = true;
  const isEditable = (el) => {
    if (!el) return false;
    const tag = (el.tagName || '').toUpperCase();
    if (tag === 'TEXTAREA') return !el.readOnly && !el.disabled;
    if (tag === 'INPUT') {
      const t = (el.type || 'text').toLowerCase();
      return !['button','submit','reset','checkbox','radio','file','image','range','color'].includes(t) && !el.readOnly && !el.disabled;
    }
    return !!el.isContentEditable;
  };
  document.addEventListener('focusin', (e) => {
    try { window.__chrominal_focus(isEditable(e.target) ? '1' : '0'); } catch (_) {}
  }, true);
  document.addEventListener('focusout', () => {
    setTimeout(() => {
      try { window.__chrominal_focus(isEditable(document.activeElement) ? '1' : '0'); } catch (_) {}
    }, 0);
  }, true);
  const sendCopy = (text) => {
    if (typeof text === 'string' && text.length > 0) {
      try { window.__chrominal_copy(text); } catch (_) {}
    }
  };
  document.addEventListener('copy', () => {
    try { sendCopy(String(window.getSelection() || '')); } catch (_) {}
  }, true);
  document.addEventListener('cut', () => {
    try { sendCopy(String(window.getSelection() || '')); } catch (_) {}
  }, true);
  let lastHasSel = false;
  document.addEventListener('selectionchange', () => {
    try {
      const hasSel = String(window.getSelection() || '').length > 0;
      if (hasSel !== lastHasSel) {
        lastHasSel = hasSel;
        window.__chrominal_selection(hasSel ? '1' : '0');
      }
    } catch (_) {}
  });
  document.addEventListener('contextmenu', (e) => {
    if (e.defaultPrevented) return;
    setTimeout(() => {
      if (e.defaultPrevented) return;
      try {
        const el = e.target && e.target.nodeType === 1 ? e.target : null;
        const link = el && el.closest ? el.closest('a[href]') : null;
        const img = el && el.tagName === 'IMG' && el.src ? String(el.src) : '';
        const sel = String(window.getSelection() || '').trim();
        window.__chrominal_contextmenu(JSON.stringify({
          x: Math.round(e.clientX),
          y: Math.round(e.clientY),
          href: link ? String(link.href || '') : '',
          src: img,
          selection: sel,
          editable: isEditable(el),
        }));
      } catch (_) {}
    }, 0);
  }, false);
  if (navigator.clipboard && navigator.clipboard.writeText) {
    const orig = navigator.clipboard.writeText.bind(navigator.clipboard);
    navigator.clipboard.writeText = (text) => {
      sendCopy(String(text));
      return orig(text).catch(() => {});
    };
  }
  if (navigator.credentials) {
    const rejectPasskey = (orig) => function(opts) {
      if (opts && opts.publicKey && opts.mediation !== 'conditional') {
        try { window.__chrominal_notice('Passkey blocked'); } catch (_) {}
        return Promise.reject(new DOMException('Passkey unavailable in headless terminal', 'NotAllowedError'));
      }
      return orig.apply(this, arguments);
    };
    if (navigator.credentials.get) {
      navigator.credentials.get = rejectPasskey(navigator.credentials.get);
    }
    if (navigator.credentials.create) {
      navigator.credentials.create = rejectPasskey(navigator.credentials.create);
    }
  }
})();
"#;

const MACOS_CANDIDATES: &[&str] = &[
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
];

const PATH_CANDIDATES: &[&str] = &[
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "brave-browser",
    "microsoft-edge",
];

pub fn discover_chrome(explicit: Option<&str>) -> Result<PathBuf, String> {
    let path_var = env::var("PATH").unwrap_or_default();
    discover_chrome_in(explicit, &path_var, cfg!(target_os = "macos"))
}

pub fn discover_chrome_in(
    explicit: Option<&str>,
    path_var: &str,
    check_macos_bundles: bool,
) -> Result<PathBuf, String> {
    if let Some(raw) = explicit {
        let p = PathBuf::from(raw);
        if p.components().count() > 1 {
            if is_executable(&p) {
                return Ok(p);
            }
            return Err(format!("configured Chrome binary not found: {raw}"));
        }
        if let Some(found) = find_in_path(raw, path_var) {
            return Ok(found);
        }
        return Err(format!("configured Chrome binary not found in PATH: {raw}"));
    }

    if check_macos_bundles {
        for candidate in MACOS_CANDIDATES {
            let p = Path::new(candidate);
            if is_executable(p) {
                return Ok(p.to_path_buf());
            }
        }
    }

    for name in PATH_CANDIDATES {
        if let Some(found) = find_in_path(name, path_var) {
            return Ok(found);
        }
    }

    Err("could not find Chrome/Chromium; install it or pass --chrome <path>".to_string())
}

fn find_in_path(name: &str, path_var: &str) -> Option<PathBuf> {
    for dir in env::split_paths(path_var) {
        let candidate = dir.join(name);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    if let Ok(meta) = std::fs::metadata(path) {
        if !meta.is_file() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            return meta.permissions().mode() & 0o111 != 0;
        }
    }
    false
}

#[cfg(target_os = "macos")]
fn is_rosetta_translated() -> bool {
    let mut translated: i32 = 0;
    let mut size = std::mem::size_of::<i32>();
    let name = b"sysctl.proc_translated\0";
    let rc = unsafe {
        libc::sysctlbyname(
            name.as_ptr() as *const libc::c_char,
            &mut translated as *mut i32 as *mut libc::c_void,
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    rc == 0 && translated == 1
}

#[cfg(not(target_os = "macos"))]
fn is_rosetta_translated() -> bool {
    false
}

pub struct ChromeProcess {
    child: Child,
    writer: File,
    next_id: u64,
    watchdog_done: Arc<(Mutex<bool>, Condvar)>,
    watchdog_fired: Arc<AtomicBool>,
    pub ack_queue: VecDeque<(String, i64)>,
}

impl ChromeProcess {
    pub fn spawn(
        chrome_bin: &Path,
        profile_dir: &Path,
        scale: f64,
        no_autoplay: bool,
    ) -> Result<(Self, File), String> {
        let pipes =
            CdpPipePair::create().map_err(|e| format!("failed to create CDP pipes: {e}"))?;
        let child_read_fd = pipes.child_read_fd;
        let child_write_fd = pipes.child_write_fd;

        let mut cmd = if is_rosetta_translated() {
            let mut c = Command::new("/usr/bin/arch");
            c.args(["-arm64", "-x86_64"]).arg(chrome_bin);
            c
        } else {
            Command::new(chrome_bin)
        };

        let stderr_stdio = env::var("CHROMINAL_CHROME_STDERR")
            .ok()
            .filter(|s| !s.is_empty())
            .and_then(|p| File::create(p).ok())
            .map(Stdio::from)
            .unwrap_or_else(Stdio::null);

        cmd.arg("--headless=new")
            .arg("--remote-debugging-pipe")
            .arg(format!("--user-data-dir={}", profile_dir.display()))
            .arg(format!("--force-device-scale-factor={scale}"))
            .arg("--hide-scrollbars")
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("--disable-extensions")
            .arg("--disable-features=PasswordManagerOnboarding,AutofillServerCommunication");
        if no_autoplay {
            cmd.arg("--autoplay-policy=user-gesture-required");
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr_stdio);

        unsafe {
            cmd.pre_exec(move || cdp::setup_child_fds(child_read_fd, child_write_fd));
        }

        let child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn {}: {e}", chrome_bin.display()))?;
        pipes.close_child_ends();

        let watchdog_done = Arc::new((Mutex::new(false), Condvar::new()));
        let watchdog_fired = Arc::new(AtomicBool::new(false));
        let pid = child.id() as libc::pid_t;
        spawn_watchdog(pid, Arc::clone(&watchdog_done), Arc::clone(&watchdog_fired));

        let proc = Self {
            child,
            writer: pipes.parent_write,
            next_id: 1,
            watchdog_done,
            watchdog_fired,
            ack_queue: VecDeque::new(),
        };
        Ok((proc, pipes.parent_read))
    }

    pub fn disarm_watchdog(&self) {
        let (lock, cvar) = &*self.watchdog_done;
        if let Ok(mut done) = lock.lock() {
            *done = true;
            cvar.notify_all();
        }
    }

    pub fn watchdog_triggered(&self) -> bool {
        self.watchdog_fired.load(Ordering::SeqCst)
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
        Ok(id)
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

    pub fn ack_all_for_session(&mut self, session_id: &str) -> Result<usize, String> {
        let mut acked = 0usize;
        while let Some((sid, frame_id)) = self.ack_queue.pop_front() {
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
            acked += 1;
        }
        Ok(acked)
    }

    pub fn install_page_hooks(&mut self, session_id: &str) -> Result<(), String> {
        self.send("Runtime.enable", json!({}), Some(session_id))?;
        self.send(
            "Emulation.setFocusEmulationEnabled",
            json!({ "enabled": true }),
            Some(session_id),
        )?;
        self.send(
            "Runtime.addBinding",
            json!({ "name": "__chrominal_copy" }),
            Some(session_id),
        )?;
        self.send(
            "Runtime.addBinding",
            json!({ "name": "__chrominal_focus" }),
            Some(session_id),
        )?;
        self.send(
            "Runtime.addBinding",
            json!({ "name": "__chrominal_notice" }),
            Some(session_id),
        )?;
        self.send(
            "Runtime.addBinding",
            json!({ "name": "__chrominal_contextmenu" }),
            Some(session_id),
        )?;
        self.send(
            "Runtime.addBinding",
            json!({ "name": "__chrominal_selection" }),
            Some(session_id),
        )?;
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
        let ua = raw_ua.replace("HeadlessChrome", "Chrome");
        self.send(
            "Emulation.setUserAgentOverride",
            json!({ "userAgent": ua }),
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
        let mods = cdp_modifiers(key.mods);
        let (key_name, code_name, text, vk) = match key.code {
            KeyCode::Char(c) => {
                let s = c.to_string();
                let t = if !key.mods.ctrl && !key.mods.alt && !key.mods.super_key {
                    Some(s.clone())
                } else {
                    None
                };
                (s, String::new(), t, c as u32)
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
        self.disarm_watchdog();
        let _ = self.send("Browser.close", json!({}), None);
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            thread::sleep(Duration::from_millis(25));
        }

        let pid = self.child.id() as libc::pid_t;
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
        let term_deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < term_deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            thread::sleep(Duration::from_millis(25));
        }

        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ChromeProcess {
    fn drop(&mut self) {
        self.disarm_watchdog();
        if let Ok(None) = self.child.try_wait() {
            self.shutdown();
        }
    }
}

pub fn cdp_modifiers(m: crate::term::input::Modifiers) -> u32 {
    let mut mods = 0u32;
    if m.alt {
        mods |= 1;
    }
    if m.ctrl {
        mods |= 2;
    }
    if m.super_key {
        mods |= 4;
    }
    if m.shift {
        mods |= 8;
    }
    mods
}

fn spawn_watchdog(pid: libc::pid_t, done: Arc<(Mutex<bool>, Condvar)>, fired: Arc<AtomicBool>) {
    thread::spawn(move || {
        let (lock, cvar) = &*done;
        let guard = match lock.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        let (guard, _) = match cvar.wait_timeout_while(guard, Duration::from_secs(20), |d| !*d) {
            Ok(res) => res,
            Err(_) => return,
        };
        if !*guard {
            fired.store(true, Ordering::SeqCst);
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
            eprintln!(
                "chrominal: Chrome did not respond within 20s and was terminated.\n\
                 On headless SSH environments where keychain prompts block startup, \
                 consider --use-mock-keychain (macOS) or --password-store=basic (Linux)."
            );
        }
    });
}

#[allow(dead_code)]
pub struct WindowTracker {
    pub window_id: Option<i64>,
    pub learned_margin: (u32, u32),
    pub requested_viewport: (u32, u32),
    recent_viewports: VecDeque<(u32, u32)>,
    pub needs_screencast_restart: bool,
}

#[allow(dead_code)]
impl WindowTracker {
    pub fn new(is_macos: bool) -> Self {
        Self {
            window_id: None,
            learned_margin: if is_macos { (0, 143) } else { (0, 0) },
            requested_viewport: (800, 600),
            recent_viewports: VecDeque::new(),
            needs_screencast_restart: false,
        }
    }

    pub fn desired_window_bounds(&mut self, viewport: (u32, u32)) -> (u32, u32) {
        if self.requested_viewport != viewport {
            self.recent_viewports.push_back(self.requested_viewport);
            while self.recent_viewports.len() > 8 {
                self.recent_viewports.pop_front();
            }
            self.requested_viewport = viewport;
        }
        (
            viewport.0.saturating_add(self.learned_margin.0).max(500),
            viewport.1.saturating_add(self.learned_margin.1).max(100),
        )
    }

    pub fn is_stale_frame(&self, frame_css: (u32, u32)) -> bool {
        frame_css != self.requested_viewport && self.recent_viewports.contains(&frame_css)
    }

    pub fn observe_frame(&mut self, frame_css: (u32, u32), window_bounds: (u32, u32)) {
        if !self.is_stale_frame(frame_css) && window_bounds.1 > frame_css.1 {
            let dy = window_bounds.1 - frame_css.1;
            if dy <= 300 {
                self.learned_margin.1 = dy;
            }
        }
    }

    pub fn crop_rgb_if_clamped(
        mut rgb: Vec<u8>,
        frame_w: u32,
        frame_h: u32,
        target_w: u32,
    ) -> (u32, Vec<u8>) {
        if frame_w <= target_w || target_w == 0 {
            return (frame_w, rgb);
        }
        let src_stride = (frame_w * 3) as usize;
        let dst_stride = (target_w * 3) as usize;
        for y in 0..frame_h as usize {
            let src_off = y * src_stride;
            rgb.copy_within(src_off..src_off + dst_stride, y * dst_stride);
        }
        rgb.truncate(dst_stride * frame_h as usize);
        (target_w, rgb)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn discovers_binary_from_path_and_explicit() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("chrominal-bin-test-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("chromium");
        fs::write(&fake, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();

        let found = discover_chrome_in(None, dir.to_str().unwrap(), false).unwrap();
        assert_eq!(found, fake);

        let found_explicit = discover_chrome_in(Some(fake.to_str().unwrap()), "", false).unwrap();
        assert_eq!(found_explicit, fake);

        assert!(discover_chrome_in(Some("/nonexistent/chrome"), "", false).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn window_tracker_learns_margin_rejects_stale_and_crops_500px() {
        let mut wt = WindowTracker::new(true);
        assert_eq!(wt.learned_margin, (0, 143));
        let bounds = wt.desired_window_bounds((400, 300));
        assert_eq!(bounds, (500, 443));
        wt.observe_frame((400, 300), (500, 450));
        assert_eq!(wt.learned_margin.1, 150);

        let _ = wt.desired_window_bounds((600, 400));
        assert!(wt.is_stale_frame((400, 300)));
        assert!(!wt.is_stale_frame((600, 400)));

        // Crop 500px wide frame down to 400px
        let rgb = vec![42u8; 500 * 10 * 3];
        let (cw, cropped) = WindowTracker::crop_rgb_if_clamped(rgb, 500, 10, 400);
        assert_eq!(cw, 400);
        assert_eq!(cropped.len(), 400 * 10 * 3);
    }
}
