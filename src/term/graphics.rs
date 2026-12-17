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
    SharedMem,
    LocalTempFile,
    InlineZlib,
}

pub enum LocalTransfer {
    SharedMem(ShmWriter),
    TempFile(TempFrameDir),
    Inline,
}

impl LocalTransfer {
    pub fn is_local(&self) -> bool {
        !matches!(self, Self::Inline)
    }
}

pub struct ShmWriter {
    counter: u64,
    recent: VecDeque<CString>,
}

impl ShmWriter {
    pub fn new() -> Self {
        Self {
            counter: 0,
            recent: VecDeque::new(),
        }
    }

    pub fn write_rgb(&mut self, rgb: &[u8]) -> Result<String, String> {
        self.counter += 1;
        // Keep POSIX shm name <= 31 bytes (macOS PSHMNAMLEN).
        let name = format!("/chr-{}-{}", std::process::id(), self.counter);
        let c_name = CString::new(name.as_bytes()).map_err(|_| "invalid shm name".to_string())?;
        let fd = unsafe {
            libc::shm_open(
                c_name.as_ptr(),
                libc::O_CREAT | libc::O_RDWR | libc::O_EXCL,
                0o600,
            )
        };
        if fd < 0 {
            return Err(format!("shm_open failed: {}", io::Error::last_os_error()));
        }
        let len = rgb.len();
        if unsafe { libc::ftruncate(fd, len as libc::off_t) } != 0 {
            let err = io::Error::last_os_error();
            unsafe {
                libc::close(fd);
                libc::shm_unlink(c_name.as_ptr());
            }
            return Err(format!("ftruncate shm failed: {err}"));
        }
        if len > 0 {
            let ptr = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    fd,
                    0,
                )
            };
            if ptr == libc::MAP_FAILED {
                let err = io::Error::last_os_error();
                unsafe {
                    libc::close(fd);
                    libc::shm_unlink(c_name.as_ptr());
                }
                return Err(format!("mmap shm failed: {err}"));
            }
            unsafe {
                std::ptr::copy_nonoverlapping(rgb.as_ptr(), ptr as *mut u8, len);
                libc::munmap(ptr, len);
            }
        }
        unsafe {
            libc::close(fd);
        }
        self.recent.push_back(c_name);
        while self.recent.len() > MAX_UNREAD_TEMP_FILES {
            if let Some(old) = self.recent.pop_front() {
                unsafe {
                    libc::shm_unlink(old.as_ptr());
                }
            }
        }
        Ok(name)
    }
}

impl Drop for ShmWriter {
    fn drop(&mut self) {
        for name in self.recent.drain(..) {
            unsafe {
                libc::shm_unlink(name.as_ptr());
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ImageSpec {
    pub width: u32,
    pub height: u32,
    pub image_id: u32,
    pub placement_id: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct PlaceRect {
    pub col: u16,
    pub row: u16,
    pub src_x: u32,
    pub src_y: u32,
    pub src_w: u32,
    pub src_h: u32,
    pub offset_x: u32,
    pub offset_y: u32,
    pub dst_cols: Option<u16>,
    pub dst_rows: Option<u16>,
    pub z: i32,
}

#[derive(Debug, Clone, Copy)]
pub struct CellRect {
    pub col: u16,
    pub row: u16,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct TerminalCaps {
    pub transfer: TransferMode,
    pub force_whole_frame: bool,
    pub pixel_mouse: bool,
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
        let candidates = [PathBuf::from("/tmp"), env::temp_dir()];
        let mut last_err = String::from("no writable temp directory");
        for base in candidates {
            let template = base.join(format!("{TEMP_DIR_PREFIX}{}-XXXXXX", std::process::id()));
            let Ok(c_tmpl) = CString::new(template.as_os_str().as_bytes()) else {
                continue;
            };
            let mut buf = c_tmpl.into_bytes_with_nul();
            let ptr = unsafe { libc::mkdtemp(buf.as_mut_ptr() as *mut libc::c_char) };
            if !ptr.is_null() {
                buf.pop(); // remove trailing NUL
                let dir = PathBuf::from(OsStr::from_bytes(&buf));
                return Ok(Self {
                    dir,
                    counter: 0,
                    recent: VecDeque::new(),
                });
            }
            last_err = format!("mkdtemp failed: {}", io::Error::last_os_error());
        }
        Err(last_err)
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

pub fn probe_terminal_caps() -> Result<(TerminalCaps, LocalTransfer), String> {
    let probe_start = Instant::now();
    let mut probe_shm = ShmWriter::new();
    let shm_probe_name = probe_shm.write_rgb(&[0, 0, 0]).ok();
    let mut temp_dir = TempFrameDir::create().ok();
    let temp_probe_path = temp_dir
        .as_mut()
        .and_then(|d| d.write_rgb_file(&[0, 0, 0]).ok());

    let mut query = Vec::new();
    // 1. Kitty inline graphics query
    query.extend_from_slice(b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\");
    // 2. Kitty POSIX shared-memory query (preferred local zero-copy path)
    if let Some(ref name) = shm_probe_name {
        let b64 = base64::encode(name.as_bytes());
        query.extend_from_slice(
            format!("\x1b_Gi=33,s=1,v=1,S=3,a=q,t=s,f=24;{b64}\x1b\\").as_bytes(),
        );
    }
    // 3. Kitty temp-file query (fallback local FS vs SSH)
    if let Some(ref p) = temp_probe_path {
        let b64 = base64::encode(p.as_os_str().as_bytes());
        query.extend_from_slice(format!("\x1b_Gi=32,s=1,v=1,a=q,t=t,f=24;{b64}\x1b\\").as_bytes());
    }
    // 4. SGR pixel-mouse (mode 1016) DECRQM query
    query.extend_from_slice(b"\x1b[?1016$p");
    // 5. XTVERSION + DA1 sentinel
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

    let shm_ok = kitty_reply_ok(&text, 33);
    let temp_ok = kitty_reply_ok(&text, 32);
    let (transfer, local_tx) = if shm_ok {
        drop(temp_dir);
        (
            TransferMode::SharedMem,
            LocalTransfer::SharedMem(ShmWriter::new()),
        )
    } else if temp_ok {
        if let Some(dir) = temp_dir {
            (TransferMode::LocalTempFile, LocalTransfer::TempFile(dir))
        } else {
            (TransferMode::InlineZlib, LocalTransfer::Inline)
        }
    } else {
        drop(temp_dir);
        (TransferMode::InlineZlib, LocalTransfer::Inline)
    };
    let local_fs = local_tx.is_local();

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
                "local_fs": local_fs,
                "force_whole": force_whole_frame,
                "pixel_mouse": pixel_mouse,
                "xtversion": xtversion,
                "term_program": term_program,
                "raw_reply_preview": preview,
            }),
        );
    }

    Ok((
        TerminalCaps {
            transfer,
            force_whole_frame,
            pixel_mouse,
            xtversion,
        },
        local_tx,
    ))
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

pub fn encode_whole_png_frame(
    png_bytes: &[u8],
    image_id: u32,
    placement_id: u32,
    rect: CellRect,
) -> Vec<u8> {
    let b64 = base64::encode(png_bytes);
    let mut out = Vec::with_capacity(b64.len() + 256);
    out.extend_from_slice(format!("\x1b[{};{}H", rect.row + 1, rect.col + 1).as_bytes());
    write_chunked_apc(
        &mut out,
        &format!(
            "a=T,f=100,t=d,i={image_id},p={placement_id},c={},r={},q=2,C=1,z={PAGE_BASE_Z}",
            rect.cols, rect.rows
        ),
        b64.as_bytes(),
    );
    out
}

fn format_place_extras(place: PlaceRect) -> String {
    let mut extras = String::new();
    if place.offset_x > 0 {
        extras.push_str(&format!(",X={}", place.offset_x));
    }
    if place.offset_y > 0 {
        extras.push_str(&format!(",Y={}", place.offset_y));
    }
    if let Some(c) = place.dst_cols {
        extras.push_str(&format!(",c={c}"));
    }
    if let Some(r) = place.dst_rows {
        extras.push_str(&format!(",r={r}"));
    }
    extras
}

pub fn encode_png_upload_and_place(
    out: &mut Vec<u8>,
    png_bytes: &[u8],
    spec: ImageSpec,
    place: PlaceRect,
) {
    let b64 = base64::encode(png_bytes);
    out.extend_from_slice(format!("\x1b[{};{}H", place.row + 1, place.col + 1).as_bytes());
    let extras = format_place_extras(place);
    let header = format!(
        "a=T,f=100,t=d,i={},p={},q=2,C=1,z={}{extras}",
        spec.image_id, spec.placement_id, place.z
    );
    write_chunked_apc(out, &header, b64.as_bytes());
}

pub fn encode_rgb_upload_and_place(
    out: &mut Vec<u8>,
    rgb: &[u8],
    spec: ImageSpec,
    place: PlaceRect,
    local_tx: &mut LocalTransfer,
) {
    out.extend_from_slice(format!("\x1b[{};{}H", place.row + 1, place.col + 1).as_bytes());
    let extras = format_place_extras(place);

    match local_tx {
        LocalTransfer::SharedMem(shm) => {
            if let Ok(name) = shm.write_rgb(rgb) {
                let b64 = base64::encode(name.as_bytes());
                out.extend_from_slice(
                    format!(
                        "\x1b_Ga=T,f=24,t=s,s={},v={},S={},i={},p={},q=2,C=1,z={}{extras};{b64}\x1b\\",
                        spec.width,
                        spec.height,
                        rgb.len(),
                        spec.image_id,
                        spec.placement_id,
                        place.z
                    )
                    .as_bytes(),
                );
                return;
            }
        }
        LocalTransfer::TempFile(dir) => {
            if let Ok(path) = dir.write_rgb_file(rgb) {
                let b64 = base64::encode(path.as_os_str().as_bytes());
                out.extend_from_slice(
                    format!(
                        "\x1b_Ga=T,f=24,t=t,s={},v={},i={},p={},q=2,C=1,z={}{extras};{b64}\x1b\\",
                        spec.width, spec.height, spec.image_id, spec.placement_id, place.z
                    )
                    .as_bytes(),
                );
                return;
            }
        }
        LocalTransfer::Inline => {}
    }

    let compressed = miniz_oxide::deflate::compress_to_vec_zlib(rgb, 3);
    let b64 = base64::encode(&compressed);
    let header = format!(
        "a=T,f=24,t=d,o=z,s={},v={},i={},p={},q=2,C=1,z={}{extras}",
        spec.width, spec.height, spec.image_id, spec.placement_id, place.z
    );
    write_chunked_apc(out, &header, b64.as_bytes());
}

pub fn encode_placement(out: &mut Vec<u8>, image_id: u32, placement_id: u32, place: PlaceRect) {
    out.extend_from_slice(format!("\x1b[{};{}H", place.row + 1, place.col + 1).as_bytes());
    out.extend_from_slice(
        format!(
            "\x1b_Ga=p,i={image_id},p={placement_id},x={},y={},w={},h={},X={},Y={},q=2,C=1,z={};\x1b\\",
            place.src_x, place.src_y, place.src_w, place.src_h, place.offset_x, place.offset_y, place.z
        )
        .as_bytes(),
    );
}

pub fn encode_delete_image(out: &mut Vec<u8>, image_id: u32) {
    out.extend_from_slice(format!("\x1b_Ga=d,d=I,i={image_id},q=2;\x1b\\").as_bytes());
}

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

pub fn decode_image_rgb(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>, bool), String> {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        let (w, h, rgb) = decode_jpeg_rgb(bytes)?;
        Ok((w, h, rgb, true))
    } else {
        let (w, h, rgb) = decode_png_rgb(bytes)?;
        Ok((w, h, rgb, false))
    }
}

pub fn decode_jpeg_rgb(jpeg_bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut decoder = zune_jpeg::JpegDecoder::new(jpeg_bytes);
    let pixels = decoder
        .decode()
        .map_err(|e| format!("JPEG decode error: {e}"))?;
    let info = decoder
        .info()
        .ok_or_else(|| "JPEG missing header info".to_string())?;
    let w = info.width as u32;
    let h = info.height as u32;
    let expected_rgb = (w as usize) * (h as usize) * 3;
    let rgb = if pixels.len() == expected_rgb {
        pixels
    } else if pixels.len() == (w as usize) * (h as usize) {
        let mut out = Vec::with_capacity(expected_rgb);
        for g in pixels {
            out.extend_from_slice(&[g, g, g]);
        }
        out
    } else if pixels.len() == (w as usize) * (h as usize) * 4 {
        let mut out = Vec::with_capacity(expected_rgb);
        for px in pixels.as_chunks::<4>().0 {
            out.extend_from_slice(&px[..3]);
        }
        out
    } else {
        return Err(format!(
            "unexpected JPEG output size: {} for {w}x{h}",
            pixels.len()
        ));
    };
    Ok((w, h, rgb))
}

pub fn decode_png_rgb(png_bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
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
    let rgb = match info.color_type {
        png::ColorType::Rgb => {
            buf.truncate(info.buffer_size());
            buf
        }
        png::ColorType::Rgba => {
            let mut out = Vec::with_capacity((info.width * info.height * 3) as usize);
            for px in raw.as_chunks::<4>().0 {
                out.extend_from_slice(&px[..3]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity((info.width * info.height * 3) as usize);
            for &g in raw {
                out.extend_from_slice(&[g, g, g]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity((info.width * info.height * 3) as usize);
            for px in raw.as_chunks::<2>().0 {
                out.extend_from_slice(&[px[0], px[0], px[0]]);
            }
            out
        }
        other => return Err(format!("unsupported PNG color type: {other:?}")),
    };
    Ok((info.width, info.height, rgb))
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
    fn shm_writer_creates_readable_object() {
        let mut shm = ShmWriter::new();
        let data = [10u8, 20, 30, 40, 50, 60];
        let name = shm.write_rgb(&data).unwrap();
        assert!(name.len() <= 31);
        let c_name = CString::new(name.as_bytes()).unwrap();
        let fd = unsafe { libc::shm_open(c_name.as_ptr(), libc::O_RDONLY, 0) };
        assert!(fd >= 0);
        let mut read_buf = [0u8; 6];
        let n = unsafe { libc::read(fd, read_buf.as_mut_ptr() as *mut _, read_buf.len()) };
        unsafe {
            libc::close(fd);
            libc::shm_unlink(c_name.as_ptr());
        }
        assert_eq!(n, 6);
        assert_eq!(read_buf, data);
    }
}
