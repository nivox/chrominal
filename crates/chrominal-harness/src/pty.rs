#![allow(dead_code)]

use std::ffi::CStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::io::{FromRawFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::render;
use crate::vterm::{TermConfig, VirtualTerm};

#[derive(Default, Clone, Copy)]
pub struct PtySpawnOptions<'a> {
    pub extra_env: &'a [(&'a str, &'a str)],
    pub pty_bps: u64,
}

pub struct PtySession {
    child: Child,
    master_write: File,
    pub term: Arc<(Mutex<VirtualTerm>, Condvar)>,
    pub temp_root: PathBuf,
    pub profile_marker: String,
    owns_temp_root: bool,
    report_winsize_px: bool,
}

impl PtySession {
    pub fn spawn(
        bin: &Path,
        args: &[&str],
        cols: u16,
        rows: u16,
        cell_w: u16,
        cell_h: u16,
        config: TermConfig,
    ) -> Self {
        Self::spawn_with_options(
            bin,
            args,
            cols,
            rows,
            cell_w,
            cell_h,
            config,
            PtySpawnOptions::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_with_options(
        bin: &Path,
        args: &[&str],
        cols: u16,
        rows: u16,
        cell_w: u16,
        cell_h: u16,
        config: TermConfig,
        opts: PtySpawnOptions<'_>,
    ) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let profile_marker = format!("chrominal-harness-{}-{nanos}", std::process::id());
        let temp_root = std::env::temp_dir().join(&profile_marker);
        Self::spawn_with_root(
            bin,
            temp_root,
            profile_marker,
            true,
            args,
            cols,
            rows,
            cell_w,
            cell_h,
            config,
            opts,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_sharing_profile(
        bin: &Path,
        other: &PtySession,
        args: &[&str],
        cols: u16,
        rows: u16,
        cell_w: u16,
        cell_h: u16,
        config: TermConfig,
    ) -> Self {
        Self::spawn_with_root(
            bin,
            other.temp_root.clone(),
            other.profile_marker.clone(),
            false,
            args,
            cols,
            rows,
            cell_w,
            cell_h,
            config,
            PtySpawnOptions::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_with_root(
        bin: &Path,
        temp_root: PathBuf,
        profile_marker: String,
        owns_temp_root: bool,
        args: &[&str],
        cols: u16,
        rows: u16,
        cell_w: u16,
        cell_h: u16,
        config: TermConfig,
        opts: PtySpawnOptions<'_>,
    ) -> Self {
        let report_winsize_px = config.report_winsize_px;
        let xdg_data = temp_root.join("data");
        let xdg_cfg = temp_root.join("config");
        let xdg_cache = temp_root.join("cache");
        std::fs::create_dir_all(&xdg_data).unwrap();
        std::fs::create_dir_all(&xdg_cfg).unwrap();
        std::fs::create_dir_all(&xdg_cache).unwrap();

        let (xpx, ypx) = if report_winsize_px {
            (cols * cell_w, rows * cell_h)
        } else {
            (0, 0)
        };
        let (master_fd, slave_fd) = open_pty(cols, rows, xpx, ypx);

        let mut cmd = Command::new(bin);
        cmd.args(args)
            .env("XDG_DATA_HOME", &xdg_data)
            .env("XDG_CONFIG_HOME", &xdg_cfg)
            .env("XDG_CACHE_HOME", &xdg_cache)
            .env_remove("TMUX")
            .env_remove("STY")
            .env_remove("ZELLIJ")
            .stdin(unsafe { Stdio::from_raw_fd(libc::fcntl(slave_fd, libc::F_DUPFD_CLOEXEC, 3)) })
            .stdout(unsafe { Stdio::from_raw_fd(libc::fcntl(slave_fd, libc::F_DUPFD_CLOEXEC, 3)) })
            .stderr(unsafe { Stdio::from_raw_fd(libc::fcntl(slave_fd, libc::F_DUPFD_CLOEXEC, 3)) });
        for (k, v) in opts.extra_env {
            cmd.env(k, v);
        }

        unsafe {
            cmd.pre_exec(move || {
                libc::setsid();
                libc::ioctl(0, libc::TIOCSCTTY as _, 0);
                Ok(())
            });
        }

        let child = cmd.spawn().expect("spawn chrominal in PTY");
        unsafe { libc::close(slave_fd) };

        let master_read_fd = unsafe { libc::fcntl(master_fd, libc::F_DUPFD_CLOEXEC, 3) };
        let mut master_read = unsafe { File::from_raw_fd(master_read_fd) };
        let master_write = unsafe { File::from_raw_fd(master_fd) };
        let reply_write_fd = unsafe { libc::fcntl(master_fd, libc::F_DUPFD_CLOEXEC, 3) };
        let mut reply_write = unsafe { File::from_raw_fd(reply_write_fd) };

        let term = Arc::new((
            Mutex::new(VirtualTerm::new(cols, rows, cell_w, cell_h, config)),
            Condvar::new(),
        ));
        let term_bg = Arc::clone(&term);
        let pty_bps = opts.pty_bps;

        thread::spawn(move || {
            let mut buf = [0u8; 16384];
            loop {
                match master_read.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Some(delay_us) = (n as u64 * 1_000_000).checked_div(pty_bps) {
                            if delay_us > 0 {
                                thread::sleep(Duration::from_micros(delay_us));
                            }
                        }
                        let replies = {
                            let (lock, cvar) = &*term_bg;
                            let mut vt = lock.lock().unwrap();
                            let r = vt.feed(&buf[..n]);
                            cvar.notify_all();
                            r
                        };
                        for rep in replies {
                            let _ = reply_write.write_all(&rep);
                            let _ = reply_write.flush();
                        }
                    }
                }
            }
        });

        Self {
            child,
            master_write,
            term,
            temp_root,
            profile_marker,
            owns_temp_root,
            report_winsize_px,
        }
    }

    pub fn send_bytes(&mut self, bytes: &[u8]) {
        self.master_write.write_all(bytes).unwrap();
        self.master_write.flush().unwrap();
    }

    pub fn send_str(&mut self, s: &str) {
        self.send_bytes(s.as_bytes());
    }

    pub fn send_signal(&self, sig: libc::c_int) {
        unsafe {
            libc::kill(self.child.id() as libc::pid_t, sig);
        }
    }

    pub fn wait_for<F>(&self, pred: F, timeout: Duration) -> bool
    where
        F: Fn(&VirtualTerm) -> bool,
    {
        let (lock, cvar) = &*self.term;
        let deadline = Instant::now() + timeout;
        let mut guard = lock.lock().unwrap();
        while !pred(&guard) {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return false;
            }
            let (g, _) = cvar.wait_timeout(guard, rem).unwrap();
            guard = g;
        }
        true
    }

    pub fn wait_for_image(&self, timeout: Duration) -> bool {
        self.wait_for(|vt| !vt.placements.is_empty(), timeout)
    }

    pub fn wait_for_next_image(&self, timeout: Duration) -> bool {
        let prev = {
            let (lock, _) = &*self.term;
            let vt = lock.lock().unwrap();
            (vt.kitty_stats.placements, vt.kitty_stats.image_uploads)
        };
        self.wait_for(
            |vt| (vt.kitty_stats.placements, vt.kitty_stats.image_uploads) != prev,
            timeout,
        )
    }

    pub fn wait_for_text(&self, needle: &str, timeout: Duration) -> bool {
        self.wait_for(|vt| vt.to_text().contains(needle), timeout)
    }

    pub fn wait_for_text_gone(&self, needle: &str, timeout: Duration) -> bool {
        self.wait_for(|vt| !vt.to_text().contains(needle), timeout)
    }

    pub fn sync_frame_seq(&self) -> u64 {
        let (lock, _) = &*self.term;
        lock.lock().unwrap().sync_frame_seq
    }

    pub fn kitty_kbd_level(&self) -> u8 {
        let (lock, _) = &*self.term;
        lock.lock().unwrap().kitty_kbd_level
    }

    pub fn wait_for_sync_frame(&self, after_seq: u64, timeout: Duration) -> bool {
        self.wait_for(|vt| vt.sync_frame_seq > after_seq, timeout)
    }

    pub fn wait_for_idle(&self, quiet: Duration, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut last_bytes = {
            let (lock, _) = &*self.term;
            lock.lock().unwrap().bytes_received
        };
        let mut quiet_since = Instant::now();
        while Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
            let cur_bytes = {
                let (lock, _) = &*self.term;
                lock.lock().unwrap().bytes_received
            };
            if cur_bytes != last_bytes {
                last_bytes = cur_bytes;
                quiet_since = Instant::now();
            } else if quiet_since.elapsed() >= quiet {
                return true;
            }
        }
        false
    }

    pub fn text(&self) -> String {
        let (lock, _) = &*self.term;
        lock.lock().unwrap().to_text()
    }

    pub fn resize(&mut self, cols: u16, rows: u16, cell_w: u16, cell_h: u16) {
        {
            let (lock, _) = &*self.term;
            let mut vt = lock.lock().unwrap();
            vt.resize(cols, rows, cell_w, cell_h);
        }
        let (xpx, ypx) = if self.report_winsize_px {
            (cols * cell_w, rows * cell_h)
        } else {
            (0, 0)
        };
        let ws = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: xpx,
            ws_ypixel: ypx,
        };
        use std::os::unix::io::AsRawFd;
        unsafe {
            libc::ioctl(self.master_write.as_raw_fd(), libc::TIOCSWINSZ, &ws);
            libc::kill(self.child.id() as libc::pid_t, libc::SIGWINCH);
        }
    }

    pub fn wait_for_exit(&mut self, timeout: Duration) -> ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                panic!("chrominal did not exit within {}s", timeout.as_secs());
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    pub fn dump_if_configured(&self, name: &str) {
        if let Ok(dir) = std::env::var("SMOKE_DUMP_DIR") {
            let dir = PathBuf::from(dir);
            let _ = std::fs::create_dir_all(&dir);
            let (lock, _) = &*self.term;
            let vt = lock.lock().unwrap();
            let _ = std::fs::write(dir.join(format!("{name}.txt")), vt.to_text());
            let _ = render::save_png(&vt, &dir.join(format!("{name}.png")));
        }
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if self.owns_temp_root {
            let _ = std::fs::remove_dir_all(&self.temp_root);
        }
    }
}

pub fn processes_matching(needle: &str) -> Vec<(u32, String)> {
    let out = Command::new("ps")
        .args(["-e", "-ww", "-o", "pid=,args="])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let (pid, cmd) = line.trim().split_once(' ')?;
            Some((pid.parse().ok()?, cmd.to_string()))
        })
        .filter(|(pid, cmd)| *pid != std::process::id() && cmd.contains(needle))
        .collect()
}

fn open_pty(cols: u16, rows: u16, xpixel: u16, ypixel: u16) -> (RawFd, RawFd) {
    unsafe {
        let master = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        assert!(master >= 0, "posix_openpt failed");
        assert_eq!(libc::grantpt(master), 0, "grantpt failed");
        assert_eq!(libc::unlockpt(master), 0, "unlockpt failed");
        #[cfg(target_os = "linux")]
        let name = {
            let mut name_buf = [0 as libc::c_char; 128];
            assert_eq!(
                libc::ptsname_r(master, name_buf.as_mut_ptr(), name_buf.len()),
                0,
                "ptsname_r failed"
            );
            CStr::from_ptr(name_buf.as_ptr()).to_owned()
        };
        #[cfg(not(target_os = "linux"))]
        let name = {
            static PTSNAME_LOCK: Mutex<()> = Mutex::new(());
            let _g = PTSNAME_LOCK.lock().unwrap();
            let ptr = libc::ptsname(master);
            assert!(!ptr.is_null(), "ptsname failed");
            CStr::from_ptr(ptr).to_owned()
        };
        let slave = libc::open(
            name.as_ptr(),
            libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
        );
        assert!(slave >= 0, "open slave pty failed");

        let ws = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: xpixel,
            ws_ypixel: ypixel,
        };
        libc::ioctl(master, libc::TIOCSWINSZ, &ws);
        (master, slave)
    }
}
