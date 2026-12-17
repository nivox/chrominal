use std::io::{self, Cursor, Write};
use std::time::{Duration, Instant};

use crate::base64;
use crate::term::tty;

pub const PAGE_BASE_Z: i32 = -2_000_000_000;
const CHUNK_SIZE: usize = 4096;

pub fn probe_kitty_graphics() -> Result<(), String> {
    let mut out = io::stdout().lock();
    out.write_all(b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c")
        .map_err(|e| format!("failed to write Kitty probe: {e}"))?;
    out.flush()
        .map_err(|e| format!("failed to flush Kitty probe: {e}"))?;
    drop(out);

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
        let mut tmp = [0u8; 256];
        let n = unsafe { libc::read(libc::STDIN_FILENO, tmp.as_mut_ptr() as *mut _, tmp.len()) };
        if n > 0 {
            buf.extend_from_slice(&tmp[..n as usize]);
            if has_da1_reply(&buf) {
                break;
            }
        }
    }

    let text = String::from_utf8_lossy(&buf);
    if text.contains("\x1b_Gi=31;OK") {
        return Ok(());
    }

    if let Some(mux) = tty::active_multiplexer() {
        return Err(format!(
            "terminal did not respond to Kitty graphics probe (running inside {mux}; \
             multiplexers are not supported in v1 — run directly in Kitty or Ghostty)"
        ));
    }
    Err(
        "terminal does not support the Kitty graphics protocol (no OK reply before DA1)"
            .to_string(),
    )
}

fn has_da1_reply(buf: &[u8]) -> bool {
    let s = String::from_utf8_lossy(buf);
    if let Some(idx) = s.find("\x1b[?") {
        s[idx + 3..].contains('c')
    } else {
        false
    }
}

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

    let bytes = b64.as_bytes();
    let mut offset = 0;
    let mut first = true;
    while offset < bytes.len() || first {
        let end = (offset + CHUNK_SIZE).min(bytes.len());
        let more = if end < bytes.len() { 1 } else { 0 };
        if first {
            let header = format!(
                "\x1b_Ga=T,f=100,t=d,i={image_id},p={placement_id},c={cols},r={rows},q=2,C=1,z={PAGE_BASE_Z},m={more};"
            );
            out.extend_from_slice(header.as_bytes());
            first = false;
        } else {
            out.extend_from_slice(format!("\x1b_Gm={more};").as_bytes());
        }
        out.extend_from_slice(&bytes[offset..end]);
        out.extend_from_slice(b"\x1b\\");
        offset = end;
        if more == 0 {
            break;
        }
    }
    out
}

#[allow(dead_code)]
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

#[allow(dead_code)]
pub fn rgba_to_rgb(rgba: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
    for px in rgba.as_chunks::<4>().0 {
        rgb.extend_from_slice(&px[..3]);
    }
    rgb
}
