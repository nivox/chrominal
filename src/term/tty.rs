use std::env;
use std::io::{self, Write};
use std::os::unix::io::RawFd;
use std::sync::atomic::{AtomicBool, Ordering};

static EXIT_SIGNAL: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_exit_signal(_sig: libc::c_int) {
    EXIT_SIGNAL.store(true, Ordering::SeqCst);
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
    }
}

pub fn exit_requested() -> bool {
    EXIT_SIGNAL.load(Ordering::SeqCst)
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

    pub fn enter_alt_screen(&mut self) -> io::Result<()> {
        let mut out = io::stdout().lock();
        out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H")?;
        out.flush()?;
        self.in_alt_screen = true;
        Ok(())
    }
}

impl Drop for RawTty {
    fn drop(&mut self) {
        if self.in_alt_screen {
            let mut out = io::stdout().lock();
            let _ = out.write_all(b"\x1b_Ga=d,d=A,q=2;\x1b\\\x1b[?25h\x1b[?1049l");
            let _ = out.flush();
        }
        unsafe {
            libc::tcsetattr(self.fd, libc::TCSAFLUSH, &self.orig);
        }
    }
}
