use std::env;
use std::fs::File;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::cdp::{self, CdpPipePair};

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

fn resolve_explicit_chrome(raw: &str, path_var: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(raw);
    if p.components().count() > 1 {
        return is_executable(&p)
            .then_some(p)
            .ok_or_else(|| format!("configured Chrome binary not found: {raw}"));
    }
    find_in_path(raw, path_var)
        .ok_or_else(|| format!("configured Chrome binary not found in PATH: {raw}"))
}

pub fn discover_chrome_in(
    explicit: Option<&str>,
    path_var: &str,
    check_macos_bundles: bool,
) -> Result<PathBuf, String> {
    if let Some(raw) = explicit {
        return resolve_explicit_chrome(raw, path_var);
    }
    let from_macos = check_macos_bundles
        .then(|| {
            MACOS_CANDIDATES
                .iter()
                .map(Path::new)
                .find(|p| is_executable(p))
                .map(Path::to_path_buf)
        })
        .flatten();
    from_macos
        .or_else(|| {
            PATH_CANDIDATES
                .iter()
                .find_map(|name| find_in_path(name, path_var))
        })
        .ok_or_else(|| "could not find Chrome/Chromium; install it or pass --chrome <path>".into())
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

pub fn launch_gui(chrome_bin: &Path, profile_dir: &Path, url: Option<&str>) -> Result<(), String> {
    let mut cmd = if is_rosetta_translated() {
        let mut c = Command::new("/usr/bin/arch");
        c.args(["-arm64", "-x86_64"]).arg(chrome_bin);
        c
    } else {
        Command::new(chrome_bin)
    };
    cmd.arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("--no-first-run")
        .arg("--no-default-browser-check");
    if let Some(u) = url.filter(|s| !s.is_empty() && *s != "about:blank") {
        cmd.arg(u);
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
    cmd.spawn()
        .map_err(|e| format!("failed to launch Chrome GUI: {e}"))?;
    Ok(())
}

pub struct ChromeProcess {
    child: Child,
    writer: File,
    watchdog_done: Arc<(Mutex<bool>, Condvar)>,
}

impl ChromeProcess {
    pub fn spawn(
        chrome_bin: &Path,
        profile_dir: &Path,
        scale: f64,
        no_autoplay: bool,
        chrome_args: &[String],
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
            .arg("--disable-features=PasswordManagerOnboarding,AutofillServerCommunication,LocalNetworkAccessChecks");
        if no_autoplay {
            cmd.arg("--autoplay-policy=user-gesture-required");
        }
        for arg in chrome_args {
            cmd.arg(arg);
        }
        cmd.arg(crate::profile::start_page_url(profile_dir));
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
        let pid = child.id() as libc::pid_t;
        spawn_watchdog(pid, Arc::clone(&watchdog_done));

        let proc = Self {
            child,
            writer: pipes.parent_write,
            watchdog_done,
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

    pub fn send_raw(&mut self, msg: &Value) -> Result<(), String> {
        cdp::write_frame(&mut self.writer, msg)
    }

    pub fn shutdown(&mut self) {
        self.disarm_watchdog();
        let _ = self.send_raw(&json!({
            "id": u64::MAX,
            "method": "Browser.close",
            "params": {},
        }));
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

fn spawn_watchdog(pid: libc::pid_t, done: Arc<(Mutex<bool>, Condvar)>) {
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
}
