use std::env;
use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;

use super::transfer::{LocalTransfer, ShmWriter, TempFrameDir, TransferMode};
use crate::term::tty;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TermColors {
    pub fg: Option<(u8, u8, u8)>,
    pub bg: Option<(u8, u8, u8)>,
    pub blue: Option<(u8, u8, u8)>,
    pub cyan: Option<(u8, u8, u8)>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct TerminalCaps {
    pub transfer: TransferMode,
    pub force_whole_frame: bool,
    pub pixel_mouse: bool,
    pub xtversion: String,
    pub colors: TermColors,
}

fn write_probe_queries(
    shm_probe_name: Option<&str>,
    temp_probe_path: Option<&std::path::Path>,
) -> Result<(), String> {
    let mut query = Vec::new();
    // 1. Kitty inline graphics query
    query.extend_from_slice(b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\");
    // 2. Kitty POSIX shared-memory query (preferred local zero-copy path)
    if let Some(name) = shm_probe_name {
        let b64 = BASE64.encode(name.as_bytes());
        query.extend_from_slice(
            format!("\x1b_Gi=33,s=1,v=1,S=3,a=q,t=s,f=24;{b64}\x1b\\").as_bytes(),
        );
    }
    // 3. Kitty temp-file query (fallback local FS vs SSH)
    if let Some(p) = temp_probe_path {
        let b64 = BASE64.encode(p.as_os_str().as_bytes());
        query.extend_from_slice(format!("\x1b_Gi=32,s=1,v=1,a=q,t=t,f=24;{b64}\x1b\\").as_bytes());
    }
    // 4. SGR pixel-mouse (mode 1016) DECRQM query
    query.extend_from_slice(b"\x1b[?1016$p");
    // 5. Terminal default fg/bg and ANSI blue/cyan colors (OSC 10/11/4)
    query.extend_from_slice(b"\x1b]10;?\x1b\\\x1b]11;?\x1b\\\x1b]4;4;?\x1b\\\x1b]4;6;?\x1b\\");
    // 6. XTVERSION + DA1 sentinel
    query.extend_from_slice(b"\x1b[>q\x1b[c");

    let mut out = io::stdout().lock();
    out.write_all(&query)
        .map_err(|e| format!("failed to write terminal probe: {e}"))?;
    out.flush()
        .map_err(|e| format!("failed to flush terminal probe: {e}"))
}

fn read_probe_replies(timeout: Duration) -> Vec<u8> {
    let mut buf = Vec::new();
    let deadline = Instant::now() + timeout;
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
        let mut tmp = [0u8; 512];
        let n = unsafe { libc::read(libc::STDIN_FILENO, tmp.as_mut_ptr() as *mut _, tmp.len()) };
        if n > 0 {
            buf.extend_from_slice(&tmp[..n as usize]);
            if has_da1_reply(&buf) {
                break;
            }
        }
    }
    buf
}

fn resolve_local_transfer(
    text: &str,
    temp_dir: Option<TempFrameDir>,
) -> (TransferMode, LocalTransfer) {
    if kitty_reply_ok(text, 33) {
        return (
            TransferMode::SharedMem,
            LocalTransfer::SharedMem(ShmWriter::new()),
        );
    }
    if kitty_reply_ok(text, 32) {
        if let Some(dir) = temp_dir {
            return (TransferMode::LocalTempFile, LocalTransfer::TempFile(dir));
        }
    }
    (TransferMode::InlineZlib, LocalTransfer::Inline)
}

pub fn probe_terminal_caps() -> Result<(TerminalCaps, LocalTransfer), String> {
    let probe_start = Instant::now();
    let mut probe_shm = ShmWriter::new();
    let shm_probe_name = probe_shm.write_rgb(&[0, 0, 0]).ok();
    let mut temp_dir = TempFrameDir::create().ok();
    let temp_probe_path = temp_dir
        .as_mut()
        .and_then(|d| d.write_rgb_file(&[0, 0, 0]).ok());

    write_probe_queries(shm_probe_name.as_deref(), temp_probe_path.as_deref())?;
    let buf = read_probe_replies(Duration::from_secs(1));

    drop(probe_shm);
    if let Some(p) = temp_probe_path {
        let _ = fs::remove_file(p);
    }

    let text = String::from_utf8_lossy(&buf);
    if !kitty_reply_ok(&text, 31) {
        if let Some(mux) = tty::active_multiplexer() {
            return Err(format!(
                "terminal did not respond to Kitty graphics probe (running inside {mux}; \
                 multiplexers are not supported in v1 — run directly in Kitty or Ghostty)"
            ));
        }
        return Err(
            "terminal does not support the Kitty graphics protocol (no OK reply before DA1)"
                .to_string(),
        );
    }

    let (transfer, local_tx) = resolve_local_transfer(&text, temp_dir);
    let xtversion = parse_xtversion(&text).unwrap_or_default();
    let term_program = env::var("TERM_PROGRAM").unwrap_or_default();
    let force_whole_frame = is_wezterm(&xtversion, &term_program);
    let pixel_mouse = parse_decrqm_supported(&text, 1016);

    if crate::trace::is_enabled() {
        let preview: String = text
            .chars()
            .take(120)
            .map(|c| {
                if c == '\x1b' {
                    '^'
                } else if c.is_control() {
                    '.'
                } else {
                    c
                }
            })
            .collect();
        crate::trace::log(
            "caps",
            serde_json::json!({
                "probe_ms": (probe_start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0,
                "transfer": format!("{transfer:?}"),
                "local_fs": local_tx.is_local(),
                "force_whole": force_whole_frame,
                "pixel_mouse": pixel_mouse,
                "xtversion": xtversion,
                "term_program": term_program,
                "raw_reply_preview": preview,
            }),
        );
    }

    let colors = parse_osc_colors(&text);

    Ok((
        TerminalCaps {
            transfer,
            force_whole_frame,
            pixel_mouse,
            xtversion,
            colors,
        },
        local_tx,
    ))
}

fn parse_osc_component(hex: &str) -> Option<u8> {
    let val = u32::from_str_radix(hex, 16).ok()?;
    match hex.len() {
        1 => Some((val * 17) as u8),
        2 => Some(val as u8),
        3 => Some((val >> 4) as u8),
        4 => Some((val >> 8) as u8),
        _ => None,
    }
}

fn parse_osc_rgb(text: &str, prefix: &str) -> Option<(u8, u8, u8)> {
    let start = text.find(prefix)?;
    let rest = &text[start + prefix.len()..];
    let end = rest
        .find('\x07')
        .into_iter()
        .chain(rest.find("\x1b\\"))
        .min()?;
    let payload = &rest[..end];
    let rgb = payload.strip_prefix("rgb:")?;
    let mut parts = rgb.split('/');
    let r = parse_osc_component(parts.next()?)?;
    let g = parse_osc_component(parts.next()?)?;
    let b = parse_osc_component(parts.next()?)?;
    Some((r, g, b))
}

pub fn parse_osc_colors(text: &str) -> TermColors {
    TermColors {
        fg: parse_osc_rgb(text, "\x1b]10;"),
        bg: parse_osc_rgb(text, "\x1b]11;"),
        blue: parse_osc_rgb(text, "\x1b]4;4;"),
        cyan: parse_osc_rgb(text, "\x1b]4;6;"),
    }
}

pub fn is_wezterm(xtversion: &str, term_program: &str) -> bool {
    xtversion.to_ascii_lowercase().contains("wezterm")
        || term_program.to_ascii_lowercase().contains("wezterm")
}

pub fn parse_decrqm_supported(text: &str, mode: u16) -> bool {
    let prefix = format!("\x1b[?{mode};");
    let Some(pos) = text.find(&prefix) else {
        return false;
    };
    let rest = &text[pos + prefix.len()..];
    let Some(end) = rest.find("$y") else {
        return false;
    };
    matches!(&rest[..end], "1" | "2")
}

fn parse_xtversion(text: &str) -> Option<String> {
    let start = text.find("\x1bP>|")?;
    let rest = &text[start + 4..];
    let end = rest.find("\x1b\\")?;
    Some(rest[..end].to_string())
}

fn has_da1_reply(buf: &[u8]) -> bool {
    let s = String::from_utf8_lossy(buf);
    if let Some(idx) = s.find("\x1b[?") {
        s[idx + 3..].contains('c')
    } else {
        false
    }
}

pub fn kitty_reply_ok(text: &str, id: u32) -> bool {
    let prefix = format!("\x1b_Gi={id}");
    let mut rest = text;
    while let Some(pos) = rest.find(&prefix) {
        let after = &rest[pos + prefix.len()..];
        let next_ch = after.as_bytes().first().copied();
        if matches!(next_ch, Some(b';') | Some(b',')) {
            if let Some(end) = after.find("\x1b\\") {
                if after[..end].ends_with(";OK") {
                    return true;
                }
            }
        }
        rest = after;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_frame_path_contains_kitty_marker() {
        let mut dir = TempFrameDir::create().unwrap();
        let p = dir.write_rgb_file(&[1, 2, 3]).unwrap();
        assert!(p.to_string_lossy().contains("tty-graphics-protocol"));
        assert!(p.exists());
    }

    #[test]
    fn detects_wezterm() {
        assert!(is_wezterm("WezTerm 20240203", ""));
        assert!(is_wezterm("", "WezTerm"));
        assert!(!is_wezterm("kitty(0.35.0)", "kitty"));
    }

    #[test]
    fn parses_decrqm_pixel_mouse_reply() {
        assert!(parse_decrqm_supported("\x1b[?1016;1$y", 1016));
        assert!(parse_decrqm_supported("abc\x1b[?1016;2$ydef", 1016));
        assert!(!parse_decrqm_supported("\x1b[?1016;0$y", 1016));
        assert!(!parse_decrqm_supported("\x1b[?1016;4$y", 1016));
        assert!(!parse_decrqm_supported("\x1b[?62;c", 1016));
    }

    #[test]
    fn parses_osc_color_replies() {
        let reply = "\x1b]10;rgb:e2e2/e5e5/ecec\x1b\\\x1b]11;rgb:16/18/1d\x07\x1b]4;4;rgb:7cc4/fafa/ffff\x1b\\";
        let c = parse_osc_colors(reply);
        assert_eq!(c.fg, Some((0xe2, 0xe5, 0xec)));
        assert_eq!(c.bg, Some((0x16, 0x18, 0x1d)));
        assert_eq!(c.blue, Some((0x7c, 0xfa, 0xff)));
        assert_eq!(c.cyan, None);
    }
}
