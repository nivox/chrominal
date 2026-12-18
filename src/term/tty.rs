use std::env;
use std::io::{self, Write};
use std::os::unix::io::RawFd;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Condvar, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

static EXIT_SIGNAL: AtomicBool = AtomicBool::new(false);
static WINCH_SIGNAL: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_exit_signal(_sig: libc::c_int) {
    EXIT_SIGNAL.store(true, Ordering::SeqCst);
}

extern "C" fn handle_winch_signal(_sig: libc::c_int) {
    WINCH_SIGNAL.store(true, Ordering::SeqCst);
}

pub fn install_signal_handlers() {
    unsafe {
        libc::signal(
            libc::SIGINT,
            handle_exit_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGTERM,
            handle_exit_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGHUP,
            handle_exit_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGWINCH,
            handle_winch_signal as *const () as libc::sighandler_t,
        );
    }
}

pub fn exit_requested() -> bool {
    EXIT_SIGNAL.load(Ordering::SeqCst)
}

pub fn take_resized() -> bool {
    WINCH_SIGNAL.swap(false, Ordering::SeqCst)
}

pub fn active_multiplexer() -> Option<&'static str> {
    if env::var_os("TMUX").is_some() {
        Some("tmux")
    } else if env::var_os("STY").is_some() {
        Some("screen")
    } else if env::var_os("ZELLIJ").is_some() {
        Some("Zellij")
    } else {
        None
    }
}

pub struct RawTty {
    fd: RawFd,
    orig: libc::termios,
    in_alt_screen: bool,
}

impl RawTty {
    pub fn enter() -> Result<Self, String> {
        let fd = libc::STDIN_FILENO;
        if unsafe { libc::isatty(fd) } == 0 {
            return Err("chrominal requires an interactive TTY on stdin".to_string());
        }
        let mut orig = unsafe { std::mem::zeroed::<libc::termios>() };
        if unsafe { libc::tcgetattr(fd, &mut orig) } != 0 {
            return Err(format!("tcgetattr failed: {}", io::Error::last_os_error()));
        }
        let mut raw = orig;
        unsafe { libc::cfmakeraw(&mut raw) };
        raw.c_cc[libc::VMIN] = 0;
        raw.c_cc[libc::VTIME] = 0;
        if unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &raw) } != 0 {
            return Err(format!("tcsetattr failed: {}", io::Error::last_os_error()));
        }
        Ok(Self {
            fd,
            orig,
            in_alt_screen: false,
        })
    }

    pub fn enter_alt_screen(&mut self, pixel_mouse: bool) -> io::Result<()> {
        let mut out = io::stdout().lock();
        // Alt screen, hide cursor, focus 1004, SGR mouse 1000 + motion 1003 + 1006
        // (+ pixel 1016 when supported), bracketed paste 2004, Kitty keyboard protocol level 1.
        let seq: &[u8] = if pixel_mouse {
            b"\x1b[?1049h\x1b[?25l\x1b[?1004h\x1b[?1000;1003;1006;1016h\x1b[?2004h\x1b[>1u\x1b[2J\x1b[H"
        } else {
            b"\x1b[?1049h\x1b[?25l\x1b[?1004h\x1b[?1000;1003;1006h\x1b[?2004h\x1b[>1u\x1b[2J\x1b[H"
        };
        out.write_all(seq)?;
        out.flush()?;
        self.in_alt_screen = true;
        Ok(())
    }

    pub fn suspend_for_child(&mut self) {
        if self.in_alt_screen {
            let mut out = io::stdout().lock();
            let _ = out.write_all(
                b"\x1b_Ga=d,d=A,q=2;\x1b\\\x1b[<u\x1b[?2004l\x1b[?1000;1003;1006;1016l\x1b[?1004l\x1b[?25h\x1b[?1049l",
            );
            let _ = out.flush();
            self.in_alt_screen = false;
        }
        unsafe {
            libc::tcsetattr(self.fd, libc::TCSAFLUSH, &self.orig);
        }
    }

    pub fn resume_from_child(&mut self, pixel_mouse: bool) -> io::Result<()> {
        let mut raw = self.orig;
        unsafe {
            libc::cfmakeraw(&mut raw);
        }
        raw.c_cc[libc::VMIN] = 0;
        raw.c_cc[libc::VTIME] = 0;
        if unsafe { libc::tcsetattr(self.fd, libc::TCSAFLUSH, &raw) } != 0 {
            return Err(io::Error::last_os_error());
        }
        self.enter_alt_screen(pixel_mouse)
    }
}

impl Drop for RawTty {
    fn drop(&mut self) {
        if self.in_alt_screen {
            let mut out = io::stdout().lock();
            let _ = out.write_all(
                b"\x1b_Ga=d,d=A,q=2;\x1b\\\x1b[<u\x1b[?2004l\x1b[?1000;1003;1006;1016l\x1b[?1004l\x1b[?25h\x1b[?1049l",
            );
            let _ = out.flush();
        }
        unsafe {
            libc::tcsetattr(self.fd, libc::TCSAFLUSH, &self.orig);
        }
    }
}

#[derive(Default)]
struct WriterState {
    pending: Option<(Vec<u8>, Instant)>,
    busy: bool,
    shutdown: bool,
}

pub struct WriterThread {
    state: Arc<(Mutex<WriterState>, Condvar)>,
    idle: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl WriterThread {
    pub fn spawn(on_idle: Option<Box<dyn Fn() + Send + 'static>>) -> Self {
        let state = Arc::new((Mutex::new(WriterState::default()), Condvar::new()));
        let idle = Arc::new(AtomicBool::new(true));
        let bg = Arc::clone(&state);
        let bg_idle = Arc::clone(&idle);
        let handle = thread::spawn(move || {
            while let Some((payload, queued_at)) = wait_next_payload(&bg) {
                let wait_ms = (queued_at.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
                let w_start = Instant::now();
                write_sync_frame(&payload);
                if crate::trace::is_enabled() {
                    let write_ms =
                        (w_start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
                    crate::trace::log(
                        "writer_flush",
                        serde_json::json!({
                            "bytes": payload.len(),
                            "wait_ms": wait_ms,
                            "write_ms": write_ms,
                        }),
                    );
                }
                if mark_writer_idle(&bg, &bg_idle) {
                    if let Some(cb) = &on_idle {
                        cb();
                    }
                }
            }
        });
        Self {
            state,
            idle,
            handle: Some(handle),
        }
    }

    pub fn is_idle(&self) -> bool {
        self.idle.load(Ordering::Acquire)
    }

    pub fn submit(&self, frame: Vec<u8>) {
        let (lock, cvar) = &*self.state;
        if let Ok(mut guard) = lock.lock() {
            self.idle.store(false, Ordering::Release);
            let bytes = frame.len();
            let queued_before = match guard.pending {
                Some((ref mut prev, _)) => {
                    let qb = prev.len();
                    prev.extend_from_slice(&frame);
                    qb
                }
                None => {
                    guard.pending = Some((frame, Instant::now()));
                    0
                }
            };
            if crate::trace::is_enabled() {
                crate::trace::log(
                    "writer_submit",
                    serde_json::json!({
                        "bytes": bytes,
                        "queued_before": queued_before,
                        "dropped": false,
                    }),
                );
            }
            cvar.notify_all();
        }
    }

    pub fn shutdown(mut self) {
        let (lock, cvar) = &*self.state;
        if let Ok(mut guard) = lock.lock() {
            guard.shutdown = true;
            cvar.notify_all();
            let deadline = Instant::now() + Duration::from_secs(1);
            while (guard.busy || guard.pending.is_some()) && Instant::now() < deadline {
                let rem = deadline.saturating_duration_since(Instant::now());
                guard = match cvar.wait_timeout(guard, rem) {
                    Ok((g, _)) => g,
                    Err(_) => break,
                };
            }
        }
        if let Some(h) = self.handle.take() {
            if h.is_finished() {
                let _ = h.join();
            }
        }
    }
}

fn wait_next_payload(bg: &(Mutex<WriterState>, Condvar)) -> Option<(Vec<u8>, Instant)> {
    let (lock, cvar) = bg;
    let mut guard = lock.lock().ok()?;
    while guard.pending.is_none() && !guard.shutdown {
        guard = cvar.wait(guard).ok()?;
    }
    let item = guard.pending.take()?;
    guard.busy = true;
    Some(item)
}

fn write_sync_frame(payload: &[u8]) {
    let mut out = io::stdout().lock();
    let _ = out.write_all(b"\x1b[?2026h");
    let _ = out.write_all(payload);
    let _ = out.write_all(b"\x1b[?2026l");
    let _ = out.flush();
}

fn mark_writer_idle(bg: &(Mutex<WriterState>, Condvar), idle: &AtomicBool) -> bool {
    let (lock, cvar) = bg;
    let Ok(mut guard) = lock.lock() else {
        return false;
    };
    guard.busy = false;
    let now_idle = guard.pending.is_none();
    if now_idle {
        idle.store(true, Ordering::Release);
    }
    cvar.notify_all();
    now_idle
}
