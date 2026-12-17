use std::collections::VecDeque;
use std::env;
use std::ffi::{CString, OsStr};
use std::fs::{self, OpenOptions};
use std::io::{self, Cursor, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::base64;
use crate::term::tty;

pub const PAGE_BASE_Z: i32 = -2_000_000_000;
const CHUNK_SIZE: usize = 4096;
const TEMP_DIR_PREFIX: &str = "tty-graphics-protocol-chrominal-";
const MAX_UNREAD_TEMP_FILES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferMode {
    LocalTempFile,
    InlineZlib,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct TerminalCaps {
    pub transfer: TransferMode,
    pub force_whole_frame: bool,
    pub xtversion: String,
}

pub struct TempFrameDir {
    dir: PathBuf,
    counter: u64,
    recent: VecDeque<PathBuf>,
}

impl TempFrameDir {
    pub fn create() -> Result<Self, String> {
        cleanup_stale_temp_dirs();
        let base = env::temp_dir();
        let template = base.join(format!("{TEMP_DIR_PREFIX}{}-XXXXXX", std::process::id()));
        let c_tmpl = CString::new(template.as_os_str().as_bytes())
            .map_err(|_| "invalid TMPDIR path".to_string())?;
        let mut buf = c_tmpl.into_bytes_with_nul();
        let ptr = unsafe { libc::mkdtemp(buf.as_mut_ptr() as *mut libc::c_char) };
        if ptr.is_null() {
            return Err(format!("mkdtemp failed: {}", io::Error::last_os_error()));
        }
        buf.pop(); // remove trailing NUL
        let dir = PathBuf::from(OsStr::from_bytes(&buf));
        Ok(Self {
            dir,
            counter: 0,
            recent: VecDeque::new(),
        })
    }

    pub fn write_rgb_file(&mut self, rgb: &[u8]) -> Result<PathBuf, String> {
        self.counter += 1;
        let path = self
            .dir
            .join(format!("tty-graphics-protocol-frame-{}.rgb", self.counter));
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(libc::O_NOFOLLOW)
            .mode(0o600)
            .open(&path)
            .map_err(|e| format!("failed to create temp frame {}: {e}", path.display()))?;
        f.write_all(rgb)
            .map_err(|e| format!("failed to write temp frame: {e}"))?;
        self.recent.push_back(path.clone());
        while self.recent.len() > MAX_UNREAD_TEMP_FILES {
            if let Some(old) = self.recent.pop_front() {
                let _ = fs::remove_file(old);
            }
        }
        Ok(path)
    }
}

impl Drop for TempFrameDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn cleanup_stale_temp_dirs() {
    let base = env::temp_dir();
    let Ok(entries) = fs::read_dir(&base) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let Some(rest) = name_str.strip_prefix(TEMP_DIR_PREFIX) else {
            continue;
        };
        let Some((pid_str, _)) = rest.split_once('-') else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<libc::pid_t>() else {
            continue;
        };
        if pid > 0 && pid != std::process::id() as libc::pid_t {
            let alive = unsafe { libc::kill(pid, 0) == 0 };
            if !alive {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

pub fn probe_terminal_caps() -> Result<(TerminalCaps, Option<TempFrameDir>), String> {
    let mut temp_dir = TempFrameDir::create().ok();
    let temp_probe_path = temp_dir
        .as_mut()
        .and_then(|d| d.write_rgb_file(&[0, 0, 0]).ok());

    let mut query = Vec::new();
    // 1. Kitty inline graphics query
    query.extend_from_slice(b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\");
    // 2. Kitty temp-file query (detects local FS vs SSH)
    if let Some(ref p) = temp_probe_path {
        let b64 = base64::encode(p.as_os_str().as_bytes());
        query.extend_from_slice(format!("\x1b_Gi=32,s=1,v=1,a=q,t=t,f=24;{b64}\x1b\\").as_bytes());
    }
    // 3. XTVERSION + DA1 sentinel
    query.extend_from_slice(b"\x1b[>q\x1b[c");

    {
        let mut out = io::stdout().lock();
        out.write_all(&query)
            .map_err(|e| format!("failed to write terminal probe: {e}"))?;
        out.flush()
            .map_err(|e| format!("failed to flush terminal probe: {e}"))?;
    }

    let mut buf = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(1);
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

    if let Some(p) = temp_probe_path {
        let _ = fs::remove_file(p);
    }

    let text = String::from_utf8_lossy(&buf);
    if !text.contains("\x1b_Gi=31;OK") {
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

    let local_fs = text.contains("\x1b_Gi=32;OK");
    let transfer = if local_fs && temp_dir.is_some() {
        TransferMode::LocalTempFile
    } else {
        temp_dir = None;
        TransferMode::InlineZlib
    };

    let xtversion = parse_xtversion(&text).unwrap_or_default();
    let term_program = env::var("TERM_PROGRAM").unwrap_or_default();
    let force_whole_frame = is_wezterm(&xtversion, &term_program);

    Ok((
        TerminalCaps {
            transfer,
            force_whole_frame,
            xtversion,
        },
        temp_dir,
    ))
}

pub fn is_wezterm(xtversion: &str, term_program: &str) -> bool {
    xtversion.to_ascii_lowercase().contains("wezterm")
        || term_program.to_ascii_lowercase().contains("wezterm")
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

#[allow(clippy::too_many_arguments)]
pub fn encode_whole_png_frame(
    png_bytes: &[u8],
    image_id: u32,
    placement_id: u32,
    col: u16,
    row: u16,
    cols: u16,
    rows: u16,
) -> Vec<u8> {
    let b64 = base64::encode(png_bytes);
    let mut out = Vec::with_capacity(b64.len() + 256);
    out.extend_from_slice(format!("\x1b[{};{}H", row + 1, col + 1).as_bytes());
    write_chunked_apc(
        &mut out,
        &format!(
            "a=T,f=100,t=d,i={image_id},p={placement_id},c={cols},r={rows},q=2,C=1,z={PAGE_BASE_Z}"
        ),
        b64.as_bytes(),
    );
    out
}

#[allow(clippy::too_many_arguments)]
pub fn encode_rgb_upload_and_place(
    out: &mut Vec<u8>,
    rgb: &[u8],
    width: u32,
    height: u32,
    image_id: u32,
    placement_id: u32,
    col: u16,
    row: u16,
    offset_x: u32,
    offset_y: u32,
    z: i32,
    temp_dir: &mut Option<TempFrameDir>,
) {
    out.extend_from_slice(format!("\x1b[{};{}H", row + 1, col + 1).as_bytes());
    let mut xy = String::new();
    if offset_x > 0 {
        xy.push_str(&format!(",X={offset_x}"));
    }
    if offset_y > 0 {
        xy.push_str(&format!(",Y={offset_y}"));
    }

    if let Some(dir) = temp_dir.as_mut() {
        if let Ok(path) = dir.write_rgb_file(rgb) {
            let b64 = base64::encode(path.as_os_str().as_bytes());
            out.extend_from_slice(
                format!(
                    "\x1b_Ga=T,f=24,t=t,s={width},v={height},i={image_id},p={placement_id},q=2,C=1,z={z}{xy};{b64}\x1b\\"
                )
                .as_bytes(),
            );
            return;
        }
    }

    let compressed = miniz_oxide::deflate::compress_to_vec_zlib(rgb, 3);
    let b64 = base64::encode(&compressed);
    let header = format!(
        "a=T,f=24,t=d,o=z,s={width},v={height},i={image_id},p={placement_id},q=2,C=1,z={z}{xy}"
    );
    write_chunked_apc(out, &header, b64.as_bytes());
}

#[allow(clippy::too_many_arguments)]
pub fn encode_placement(
    out: &mut Vec<u8>,
    image_id: u32,
    placement_id: u32,
    col: u16,
    row: u16,
    src_x: u32,
    src_y: u32,
    src_w: u32,
    src_h: u32,
    offset_x: u32,
    offset_y: u32,
    z: i32,
) {
    out.extend_from_slice(format!("\x1b[{};{}H", row + 1, col + 1).as_bytes());
    out.extend_from_slice(
        format!(
            "\x1b_Ga=p,i={image_id},p={placement_id},x={src_x},y={src_y},w={src_w},h={src_h},X={offset_x},Y={offset_y},q=2,C=1,z={z};\x1b\\"
        )
        .as_bytes(),
    );
}

pub fn encode_delete_image(out: &mut Vec<u8>, image_id: u32) {
    out.extend_from_slice(format!("\x1b_Ga=d,d=I,i={image_id},q=2;\x1b\\").as_bytes());
}

#[allow(dead_code)]
pub fn encode_delete_all(out: &mut Vec<u8>) {
    out.extend_from_slice(b"\x1b_Ga=d,d=A,q=2;\x1b\\");
}

fn write_chunked_apc(out: &mut Vec<u8>, header: &str, payload: &[u8]) {
    let mut offset = 0;
    let mut first = true;
    while offset < payload.len() || first {
        let end = (offset + CHUNK_SIZE).min(payload.len());
        let more = if end < payload.len() { 1 } else { 0 };
        if first {
            out.extend_from_slice(format!("\x1b_G{header},m={more};").as_bytes());
            first = false;
        } else {
            out.extend_from_slice(format!("\x1b_Gm={more};").as_bytes());
        }
        out.extend_from_slice(&payload[offset..end]);
        out.extend_from_slice(b"\x1b\\");
        offset = end;
        if more == 0 {
            break;
        }
    }
}

pub fn decode_png_rgba(png_bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut decoder = png::Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("PNG header decode error: {e}"))?;
    let mut buf = vec![0u8; reader.output_buffer_size().unwrap_or(0)];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("PNG frame decode error: {e}"))?;
    let raw = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => raw.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for px in raw.as_chunks::<3>().0 {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for &g in raw {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for px in raw.as_chunks::<2>().0 {
                out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
            out
        }
        other => return Err(format!("unsupported PNG color type: {other:?}")),
    };
    Ok((info.width, info.height, rgba))
}

pub fn rgba_to_rgb(rgba: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
    for px in rgba.as_chunks::<4>().0 {
        rgb.extend_from_slice(&px[..3]);
    }
    rgb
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
}
