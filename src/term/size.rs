use std::io::{self, Write};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermSize {
    pub cols: u16,
    pub rows: u16,
    pub width_px: u16,
    pub height_px: u16,
}

impl TermSize {
    pub fn query() -> Result<Self, String> {
        let mut ws = unsafe { std::mem::zeroed::<libc::winsize>() };
        let rc = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) };
        if rc != 0 || ws.ws_col == 0 || ws.ws_row == 0 {
            return Err(format!(
                "TIOCGWINSZ failed or returned 0 size: {}",
                io::Error::last_os_error()
            ));
        }
        let mut size = Self {
            cols: ws.ws_col,
            rows: ws.ws_row,
            width_px: ws.ws_xpixel,
            height_px: ws.ws_ypixel,
        };
        if size.width_px == 0 || size.height_px == 0 {
            if let Some((cell_w, cell_h)) = query_cell_px_csi16t() {
                size.width_px = size.cols.saturating_mul(cell_w);
                size.height_px = size.rows.saturating_mul(cell_h);
            } else {
                size.width_px = size.cols.saturating_mul(8);
                size.height_px = size.rows.saturating_mul(16);
            }
        }
        Ok(size)
    }

    /// Non-blocking resize check via `TIOCGWINSZ` only (never queries stdin).
    pub fn poll_ioctl(cached_cell_px: (u16, u16)) -> Result<Self, String> {
        let mut ws = unsafe { std::mem::zeroed::<libc::winsize>() };
        let rc = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) };
        if rc != 0 || ws.ws_col == 0 || ws.ws_row == 0 {
            return Err(format!(
                "TIOCGWINSZ failed or returned 0 size: {}",
                io::Error::last_os_error()
            ));
        }
        let width_px = if ws.ws_xpixel > 0 {
            ws.ws_xpixel
        } else {
            ws.ws_col.saturating_mul(cached_cell_px.0.max(1))
        };
        let height_px = if ws.ws_ypixel > 0 {
            ws.ws_ypixel
        } else {
            ws.ws_row.saturating_mul(cached_cell_px.1.max(1))
        };
        Ok(Self {
            cols: ws.ws_col,
            rows: ws.ws_row,
            width_px,
            height_px,
        })
    }

    #[allow(dead_code)]
    pub fn cell_px(&self) -> (u16, u16) {
        let cw = if self.cols > 0 && self.width_px > 0 {
            (self.width_px / self.cols).max(1)
        } else {
            8
        };
        let ch = if self.rows > 0 && self.height_px > 0 {
            (self.height_px / self.rows).max(1)
        } else {
            16
        };
        (cw, ch)
    }
}

fn query_cell_px_csi16t() -> Option<(u16, u16)> {
    let mut out = io::stdout().lock();
    if out.write_all(b"\x1b[16t").is_err() || out.flush().is_err() {
        return None;
    }
    drop(out);

    let mut buf = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(Instant::now());
        let mut pfd = libc::pollfd {
            fd: libc::STDIN_FILENO,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, rem.as_millis() as libc::c_int) };
        if rc <= 0 {
            break;
        }
        let mut tmp = [0u8; 64];
        let n = unsafe { libc::read(libc::STDIN_FILENO, tmp.as_mut_ptr() as *mut _, tmp.len()) };
        if n > 0 {
            buf.extend_from_slice(&tmp[..n as usize]);
            if let Some(res) = parse_csi16t_reply(&buf) {
                return Some(res);
            }
        }
    }
    None
}

pub fn parse_csi16t_reply(buf: &[u8]) -> Option<(u16, u16)> {
    let s = std::str::from_utf8(buf).ok()?;
    let start = s.find("\x1b[6;")?;
    let rest = &s[start + 4..];
    let end = rest.find('t')?;
    let body = &rest[..end];
    let mut parts = body.split(';');
    let cell_h: u16 = parts.next()?.parse().ok()?;
    let cell_w: u16 = parts.next()?.parse().ok()?;
    if cell_w > 0 && cell_h > 0 {
        Some((cell_w, cell_h))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_csi16t_reply() {
        assert_eq!(parse_csi16t_reply(b"\x1b[6;18;9t"), Some((9, 18)));
        assert_eq!(parse_csi16t_reply(b"junk\x1b[6;16;8tmore"), Some((8, 16)));
        assert_eq!(parse_csi16t_reply(b"\x1b[6;0;8t"), None);
    }
}
