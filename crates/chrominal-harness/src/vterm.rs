#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::io::Cursor;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Color {
    Reset,
    Rgb(u8, u8, u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub dim: bool,
    pub reverse: bool,
    pub underline: bool,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: Color::Reset,
            bg: Color::Reset,
            bold: false,
            dim: false,
            reverse: false,
            underline: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Placement {
    pub image_id: u32,
    pub placement_id: u32,
    pub col: u16,
    pub row: u16,
    pub src_x: u32,
    pub src_y: u32,
    pub src_w: u32,
    pub src_h: u32,
    pub offset_x: u32,
    pub offset_y: u32,
    pub cols: u16,
    pub rows: u16,
    pub z: i32,
    pub seq: u64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct KittyStats {
    pub total_bytes: usize,
    pub image_uploads: usize,
    pub placements: usize,
    pub deletes: usize,
}

#[derive(Debug, Clone)]
pub struct TermConfig {
    pub local_fs: bool,
    pub xtversion: String,
    pub clipboard_read: Option<String>,
    pub report_winsize_px: bool,
}

impl Default for TermConfig {
    fn default() -> Self {
        Self {
            local_fs: true,
            xtversion: "kitty(0.35.0)".to_string(),
            clipboard_read: None,
            report_winsize_px: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StyledSpan {
    pub row: u16,
    pub col: u16,
    pub width: u16,
    pub text: String,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub dim: bool,
    pub reverse: bool,
    pub underline: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlacementSnapshot {
    pub image_id: u32,
    pub placement_id: u32,
    pub col: u16,
    pub row: u16,
    pub cols: u16,
    pub rows: u16,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub z: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenSnapshot {
    pub cols: u16,
    pub rows: u16,
    pub cell_w: u16,
    pub cell_h: u16,
    pub sync_frame_seq: u64,
    pub in_sync_update: bool,
    pub bytes_received: usize,
    pub cursor_col: u16,
    pub cursor_row: u16,
    pub cursor_visible: bool,
    pub alt_screen: bool,
    pub kitty_kbd_level: u8,
    pub modes: Vec<u16>,
    pub lines: Vec<String>,
    pub styled_spans: Vec<StyledSpan>,
    pub placements: Vec<PlacementSnapshot>,
    pub kitty_stats: KittyStats,
    pub osc52_writes: Vec<String>,
}

#[derive(Debug, Clone)]
enum ParseState {
    Ground,
    Esc,
    Csi(Vec<u8>),
    Osc(Vec<u8>),
    OscEsc(Vec<u8>),
    Apc(Vec<u8>),
    ApcEsc(Vec<u8>),
}

#[derive(Debug, Default, Clone)]
struct PendingKitty {
    params: HashMap<String, String>,
    payload: Vec<u8>,
    active: bool,
}

pub struct VirtualTerm {
    pub cols: u16,
    pub rows: u16,
    pub cell_w: u16,
    pub cell_h: u16,
    pub cells: Vec<Cell>,
    pub cursor_col: u16,
    pub cursor_row: u16,
    pub cursor_visible: bool,
    pub alt_screen: bool,
    pub in_sync_update: bool,
    pub sync_frame_seq: u64,
    pub bytes_received: usize,
    pub modes: HashSet<u16>,
    pub kitty_kbd_level: u8,
    pub osc52_writes: Vec<String>,
    pub kitty_stats: KittyStats,
    pub images: HashMap<u32, RgbaImage>,
    pub placements: Vec<Placement>,
    pub config: TermConfig,
    next_seq: u64,
    cur_fg: Color,
    cur_bg: Color,
    cur_bold: bool,
    cur_dim: bool,
    cur_reverse: bool,
    cur_underline: bool,
    state: ParseState,
    pending_kitty: PendingKitty,
    utf8_buf: Vec<u8>,
}

impl VirtualTerm {
    pub fn new(cols: u16, rows: u16, cell_w: u16, cell_h: u16, config: TermConfig) -> Self {
        Self {
            cols,
            rows,
            cell_w,
            cell_h,
            cells: vec![Cell::default(); (cols as usize) * (rows as usize)],
            cursor_col: 0,
            cursor_row: 0,
            cursor_visible: true,
            alt_screen: false,
            in_sync_update: false,
            sync_frame_seq: 0,
            bytes_received: 0,
            modes: HashSet::new(),
            kitty_kbd_level: 0,
            osc52_writes: Vec::new(),
            kitty_stats: KittyStats::default(),
            images: HashMap::new(),
            placements: Vec::new(),
            config,
            next_seq: 1,
            cur_fg: Color::Reset,
            cur_bg: Color::Reset,
            cur_bold: false,
            cur_dim: false,
            cur_reverse: false,
            cur_underline: false,
            state: ParseState::Ground,
            pending_kitty: PendingKitty::default(),
            utf8_buf: Vec::new(),
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16, cell_w: u16, cell_h: u16) {
        self.cols = cols;
        self.rows = rows;
        self.cell_w = cell_w;
        self.cell_h = cell_h;
        self.cells = vec![Cell::default(); (cols as usize) * (rows as usize)];
        self.cursor_col = self.cursor_col.min(cols.saturating_sub(1));
        self.cursor_row = self.cursor_row.min(rows.saturating_sub(1));
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        self.bytes_received = self.bytes_received.saturating_add(bytes.len());
        let mut replies = Vec::new();
        for &b in bytes {
            let state = std::mem::replace(&mut self.state, ParseState::Ground);
            match state {
                ParseState::Ground => match b {
                    0x1b => self.state = ParseState::Esc,
                    b'\r' => self.cursor_col = 0,
                    b'\n' => {
                        if self.cursor_row + 1 < self.rows {
                            self.cursor_row += 1;
                        }
                    }
                    0x08 => self.cursor_col = self.cursor_col.saturating_sub(1),
                    0x00..=0x1f => {}
                    _ => self.push_utf8_byte(b),
                },
                ParseState::Esc => match b {
                    b'[' => self.state = ParseState::Csi(Vec::new()),
                    b']' => self.state = ParseState::Osc(Vec::new()),
                    b'_' => self.state = ParseState::Apc(Vec::new()),
                    _ => self.state = ParseState::Ground,
                },
                ParseState::Csi(mut buf) => {
                    if (0x40..=0x7e).contains(&b) {
                        self.handle_csi(&buf, b, &mut replies);
                        self.state = ParseState::Ground;
                    } else {
                        buf.push(b);
                        self.state = ParseState::Csi(buf);
                    }
                }
                ParseState::Osc(mut buf) => {
                    if b == 0x07 {
                        self.handle_osc(&buf, &mut replies);
                        self.state = ParseState::Ground;
                    } else if b == 0x1b {
                        self.state = ParseState::OscEsc(buf);
                    } else {
                        buf.push(b);
                        self.state = ParseState::Osc(buf);
                    }
                }
                ParseState::OscEsc(mut buf) => {
                    if b == b'\\' {
                        self.handle_osc(&buf, &mut replies);
                        self.state = ParseState::Ground;
                    } else {
                        buf.push(0x1b);
                        buf.push(b);
                        self.state = ParseState::Osc(buf);
                    }
                }
                ParseState::Apc(mut buf) => {
                    if b == 0x1b {
                        self.state = ParseState::ApcEsc(buf);
                    } else {
                        buf.push(b);
                        self.state = ParseState::Apc(buf);
                    }
                }
                ParseState::ApcEsc(mut buf) => {
                    if b == b'\\' {
                        self.handle_apc(&buf, &mut replies);
                        self.state = ParseState::Ground;
                    } else {
                        buf.push(0x1b);
                        buf.push(b);
                        self.state = ParseState::Apc(buf);
                    }
                }
            }
        }
        replies
    }

    fn push_utf8_byte(&mut self, b: u8) {
        self.utf8_buf.push(b);
        if let Ok(s) = std::str::from_utf8(&self.utf8_buf) {
            let chars: Vec<char> = s.chars().collect();
            self.utf8_buf.clear();
            for ch in chars {
                self.put_char(ch);
            }
        } else if self.utf8_buf.len() >= 4 {
            self.utf8_buf.clear();
        }
    }

    fn put_char(&mut self, ch: char) {
        if self.cursor_row < self.rows && self.cursor_col < self.cols {
            let idx =
                (self.cursor_row as usize) * (self.cols as usize) + (self.cursor_col as usize);
            self.cells[idx] = Cell {
                ch,
                fg: self.cur_fg,
                bg: self.cur_bg,
                bold: self.cur_bold,
                dim: self.cur_dim,
                reverse: self.cur_reverse,
                underline: self.cur_underline,
            };
        }
        if self.cursor_col + 1 < self.cols {
            self.cursor_col += 1;
        }
    }

    fn handle_csi(&mut self, params_raw: &[u8], final_byte: u8, replies: &mut Vec<Vec<u8>>) {
        let s = String::from_utf8_lossy(params_raw);
        match final_byte {
            b'c' if s.is_empty() || s == "0" => {
                replies.push(b"\x1b[?62;c".to_vec());
            }
            b'q' if s == ">" => {
                replies.push(format!("\x1bP>|{}\x1b\\", self.config.xtversion).into_bytes());
            }
            b't' if s == "16" => {
                replies.push(format!("\x1b[6;{};{}t", self.cell_h, self.cell_w).into_bytes());
            }
            b'p' if s == "?1016$" => {
                replies.push(b"\x1b[?1016;2$y".to_vec());
            }
            b'u' => {
                if let Some(rest) = s.strip_prefix('>') {
                    self.kitty_kbd_level = rest.parse().unwrap_or(1);
                } else if s.starts_with('<') {
                    self.kitty_kbd_level = 0;
                }
            }
            b'H' | b'f' => {
                let mut parts = s.split(';');
                let r = parts
                    .next()
                    .and_then(|v| v.parse::<u16>().ok())
                    .unwrap_or(1);
                let c = parts
                    .next()
                    .and_then(|v| v.parse::<u16>().ok())
                    .unwrap_or(1);
                self.cursor_row = r.saturating_sub(1).min(self.rows.saturating_sub(1));
                self.cursor_col = c.saturating_sub(1).min(self.cols.saturating_sub(1));
            }
            b'J' => {
                let n = s.parse::<u16>().unwrap_or(0);
                if n == 2 || n == 3 {
                    for cell in &mut self.cells {
                        *cell = Cell::default();
                    }
                }
            }
            b'K' => {
                let n = s.parse::<u16>().unwrap_or(0);
                if n == 0 {
                    for c in self.cursor_col..self.cols {
                        let idx = (self.cursor_row as usize) * (self.cols as usize) + (c as usize);
                        self.cells[idx] = Cell::default();
                    }
                }
            }
            b'h' | b'l' if s.starts_with('?') => {
                let enable = final_byte == b'h';
                for part in s[1..].split(';') {
                    if let Ok(mode) = part.parse::<u16>() {
                        if enable {
                            self.modes.insert(mode);
                        } else {
                            self.modes.remove(&mode);
                        }
                        match mode {
                            25 => self.cursor_visible = enable,
                            1049 => self.alt_screen = enable,
                            2026 => {
                                if !enable && self.in_sync_update {
                                    self.sync_frame_seq = self.sync_frame_seq.saturating_add(1);
                                }
                                self.in_sync_update = enable;
                            }
                            _ => {}
                        }
                    }
                }
            }
            b'm' => self.handle_sgr(&s),
            _ => {}
        }
    }

    fn handle_sgr(&mut self, s: &str) {
        if s.is_empty() {
            self.reset_sgr();
            return;
        }
        let nums: Vec<u16> = s
            .split(';')
            .map(|p| p.parse::<u16>().unwrap_or(0))
            .collect();
        let mut i = 0;
        while i < nums.len() {
            match nums[i] {
                0 => self.reset_sgr(),
                1 => self.cur_bold = true,
                2 => self.cur_dim = true,
                4 => self.cur_underline = true,
                7 => self.cur_reverse = true,
                22 => {
                    self.cur_bold = false;
                    self.cur_dim = false;
                }
                24 => self.cur_underline = false,
                27 => self.cur_reverse = false,
                30..=37 => self.cur_fg = ansi16((nums[i] - 30) as u8),
                39 => self.cur_fg = Color::Reset,
                40..=47 => self.cur_bg = ansi16((nums[i] - 40) as u8),
                49 => self.cur_bg = Color::Reset,
                90..=97 => self.cur_fg = ansi16((nums[i] - 90 + 8) as u8),
                100..=107 => self.cur_bg = ansi16((nums[i] - 100 + 8) as u8),
                38 | 48 => {
                    let is_fg = nums[i] == 38;
                    if i + 2 < nums.len() && nums[i + 1] == 5 {
                        let c = ansi256(nums[i + 2] as u8);
                        if is_fg {
                            self.cur_fg = c;
                        } else {
                            self.cur_bg = c;
                        }
                        i += 2;
                    } else if i + 4 < nums.len() && nums[i + 1] == 2 {
                        let c = Color::Rgb(nums[i + 2] as u8, nums[i + 3] as u8, nums[i + 4] as u8);
                        if is_fg {
                            self.cur_fg = c;
                        } else {
                            self.cur_bg = c;
                        }
                        i += 4;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    fn reset_sgr(&mut self) {
        self.cur_fg = Color::Reset;
        self.cur_bg = Color::Reset;
        self.cur_bold = false;
        self.cur_dim = false;
        self.cur_reverse = false;
        self.cur_underline = false;
    }

    fn handle_osc(&mut self, buf: &[u8], replies: &mut Vec<Vec<u8>>) {
        let s = String::from_utf8_lossy(buf);
        if let Some(rest) = s.strip_prefix("52;") {
            if let Some((_sel, data)) = rest.split_once(';') {
                if data == "?" {
                    if let Some(clip) = &self.config.clipboard_read {
                        let b64 = b64_encode(clip.as_bytes());
                        replies.push(format!("\x1b]52;c;{b64}\x1b\\").into_bytes());
                    }
                } else if let Ok(decoded) = b64_decode(data) {
                    self.osc52_writes
                        .push(String::from_utf8_lossy(&decoded).into_owned());
                }
            }
        }
    }

    fn handle_apc(&mut self, buf: &[u8], replies: &mut Vec<Vec<u8>>) {
        if !buf.starts_with(b"G") {
            return;
        }
        self.kitty_stats.total_bytes += buf.len();
        let body = &buf[1..];
        let (hdr, payload) = match body.iter().position(|&b| b == b';') {
            Some(pos) => (&body[..pos], &body[pos + 1..]),
            None => (body, &[][..]),
        };

        let mut chunk_params = HashMap::new();
        for kv in String::from_utf8_lossy(hdr).split(',') {
            if let Some((k, v)) = kv.split_once('=') {
                chunk_params.insert(k.to_string(), v.to_string());
            }
        }

        let more = chunk_params.get("m").map(|v| v == "1").unwrap_or(false);
        if !self.pending_kitty.active {
            self.pending_kitty.params = chunk_params;
            self.pending_kitty.payload.clear();
            self.pending_kitty.active = true;
        }
        self.pending_kitty.payload.extend_from_slice(payload);

        if !more {
            let params = std::mem::take(&mut self.pending_kitty.params);
            let data = std::mem::take(&mut self.pending_kitty.payload);
            self.pending_kitty.active = false;
            self.exec_kitty(&params, &data, replies);
        }
    }

    fn exec_kitty(
        &mut self,
        params: &HashMap<String, String>,
        payload_b64: &[u8],
        replies: &mut Vec<Vec<u8>>,
    ) {
        let action = params.get("a").map(|s| s.as_str()).unwrap_or("t");
        let id = params
            .get("i")
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(1);
        let quiet = params
            .get("q")
            .and_then(|s| s.parse::<u8>().ok())
            .unwrap_or(0);

        if action == "q" {
            let transfer = params.get("t").map(|s| s.as_str()).unwrap_or("d");
            if transfer == "s" {
                if self.config.local_fs {
                    if let Ok(name_bytes) = b64_decode(&String::from_utf8_lossy(payload_b64)) {
                        if let Ok(c_name) = std::ffi::CString::new(name_bytes) {
                            let fd = unsafe { libc::shm_open(c_name.as_ptr(), libc::O_RDONLY, 0) };
                            if fd >= 0 {
                                unsafe {
                                    libc::close(fd);
                                    libc::shm_unlink(c_name.as_ptr());
                                }
                                replies.push(format!("\x1b_Gi={id};OK\x1b\\").into_bytes());
                                return;
                            }
                        }
                    }
                }
                replies.push(format!("\x1b_Gi={id};ENOTSUP:remote\x1b\\").into_bytes());
            } else if transfer == "t" {
                if self.config.local_fs {
                    if let Ok(path_bytes) = b64_decode(&String::from_utf8_lossy(payload_b64)) {
                        let path = String::from_utf8_lossy(&path_bytes).into_owned();
                        if path.contains("tty-graphics-protocol")
                            && std::fs::remove_file(&path).is_ok()
                        {
                            replies.push(format!("\x1b_Gi={id};OK\x1b\\").into_bytes());
                            return;
                        }
                    }
                }
                replies.push(format!("\x1b_Gi={id};ENOTSUP:remote\x1b\\").into_bytes());
            } else {
                replies.push(format!("\x1b_Gi={id};OK\x1b\\").into_bytes());
            }
            return;
        }

        if action == "d" {
            self.kitty_stats.deletes += 1;
            let d = params.get("d").map(|s| s.as_str()).unwrap_or("a");
            match d {
                "a" | "A" => {
                    self.placements.clear();
                    if d == "A" {
                        self.images.clear();
                    }
                }
                "i" | "I" => {
                    self.placements.retain(|p| p.image_id != id);
                    if d == "I" {
                        self.images.remove(&id);
                    }
                }
                "z" | "Z" => {
                    let z = params
                        .get("z")
                        .and_then(|s| s.parse::<i32>().ok())
                        .unwrap_or(0);
                    self.placements.retain(|p| p.z != z);
                }
                _ => {}
            }
            return;
        }

        if action == "t" || action == "T" {
            if let Ok(img) = decode_kitty_image(params, payload_b64) {
                self.images.insert(id, img);
                self.kitty_stats.image_uploads += 1;
            }
        }

        if action == "T" || action == "p" {
            let pid = params
                .get("p")
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            let placement = Placement {
                image_id: id,
                placement_id: pid,
                col: self.cursor_col,
                row: self.cursor_row,
                src_x: params.get("x").and_then(|s| s.parse().ok()).unwrap_or(0),
                src_y: params.get("y").and_then(|s| s.parse().ok()).unwrap_or(0),
                src_w: params.get("w").and_then(|s| s.parse().ok()).unwrap_or(0),
                src_h: params.get("h").and_then(|s| s.parse().ok()).unwrap_or(0),
                offset_x: params.get("X").and_then(|s| s.parse().ok()).unwrap_or(0),
                offset_y: params.get("Y").and_then(|s| s.parse().ok()).unwrap_or(0),
                cols: params.get("c").and_then(|s| s.parse().ok()).unwrap_or(0),
                rows: params.get("r").and_then(|s| s.parse().ok()).unwrap_or(0),
                z: params.get("z").and_then(|s| s.parse().ok()).unwrap_or(0),
                seq: self.next_seq,
            };
            self.next_seq += 1;
            if pid != 0 {
                self.placements
                    .retain(|p| !(p.image_id == id && p.placement_id == pid));
            }
            self.placements.push(placement);
            self.kitty_stats.placements += 1;
        }

        if quiet == 0 {
            replies.push(format!("\x1b_Gi={id};OK\x1b\\").into_bytes());
        }
    }

    pub fn to_text(&self) -> String {
        let mut lines = Vec::with_capacity(self.rows as usize);
        for r in 0..self.rows as usize {
            let mut line = String::with_capacity(self.cols as usize);
            for c in 0..self.cols as usize {
                line.push(self.cells[r * (self.cols as usize) + c].ch);
            }
            lines.push(line.trim_end().to_string());
        }
        lines.join("\n")
    }
}

fn decode_kitty_image(
    params: &HashMap<String, String>,
    payload_b64: &[u8],
) -> Result<RgbaImage, String> {
    let transfer = params.get("t").map(|s| s.as_str()).unwrap_or("d");
    let raw_bytes = if transfer == "s" {
        let name_bytes = b64_decode(&String::from_utf8_lossy(payload_b64))?;
        let c_name =
            std::ffi::CString::new(name_bytes).map_err(|_| "invalid shm name".to_string())?;
        let fd = unsafe { libc::shm_open(c_name.as_ptr(), libc::O_RDONLY, 0) };
        if fd < 0 {
            return Err("shm_open failed".to_string());
        }
        let mut st = unsafe { std::mem::zeroed::<libc::stat>() };
        let rc = unsafe { libc::fstat(fd, &mut st) };
        let mut data = if rc == 0 && st.st_size > 0 {
            vec![0u8; st.st_size as usize]
        } else {
            Vec::new()
        };
        let mut off = 0usize;
        while off < data.len() {
            let n =
                unsafe { libc::read(fd, data.as_mut_ptr().add(off) as *mut _, data.len() - off) };
            if n <= 0 {
                break;
            }
            off += n as usize;
        }
        data.truncate(off);
        unsafe {
            libc::close(fd);
            libc::shm_unlink(c_name.as_ptr());
        }
        data
    } else if transfer == "t" {
        let path_bytes = b64_decode(&String::from_utf8_lossy(payload_b64))?;
        let path = String::from_utf8_lossy(&path_bytes).into_owned();
        let data = std::fs::read(&path).map_err(|e| format!("read temp {path}: {e}"))?;
        let _ = std::fs::remove_file(&path);
        data
    } else {
        b64_decode(&String::from_utf8_lossy(payload_b64))?
    };

    let data = if params.get("o").map(|s| s.as_str()) == Some("z") {
        let mut decoder = flate2::read::ZlibDecoder::new(&raw_bytes[..]);
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut decoder, &mut out)
            .map_err(|e| format!("zlib error: {e}"))?;
        out
    } else {
        raw_bytes
    };

    let fmt = params.get("f").map(|s| s.as_str()).unwrap_or("32");
    match fmt {
        "100" => {
            let mut dec = png::Decoder::new(Cursor::new(&data));
            dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
            let mut reader = dec.read_info().map_err(|e| e.to_string())?;
            let mut buf = vec![0u8; reader.output_buffer_size().unwrap_or(0)];
            let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
            let raw = &buf[..info.buffer_size()];
            let rgba = match info.color_type {
                png::ColorType::Rgba => raw.to_vec(),
                png::ColorType::Rgb => raw
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .flat_map(|p| [p[0], p[1], p[2], 255])
                    .collect(),
                _ => return Err("unsupported png".to_string()),
            };
            Ok(RgbaImage {
                width: info.width,
                height: info.height,
                rgba,
            })
        }
        "24" => {
            let w = params.get("s").and_then(|s| s.parse().ok()).unwrap_or(0);
            let h = params.get("v").and_then(|s| s.parse().ok()).unwrap_or(0);
            let rgba = data
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect();
            Ok(RgbaImage {
                width: w,
                height: h,
                rgba,
            })
        }
        "32" => {
            let w = params.get("s").and_then(|s| s.parse().ok()).unwrap_or(0);
            let h = params.get("v").and_then(|s| s.parse().ok()).unwrap_or(0);
            Ok(RgbaImage {
                width: w,
                height: h,
                rgba: data,
            })
        }
        _ => Err(format!("unsupported kitty format {fmt}")),
    }
}

fn ansi16(n: u8) -> Color {
    match n {
        0 => Color::Rgb(24, 24, 32),
        1 => Color::Rgb(220, 70, 70),
        2 => Color::Rgb(70, 190, 100),
        3 => Color::Rgb(230, 195, 70),
        4 => Color::Rgb(70, 130, 230),
        5 => Color::Rgb(190, 90, 210),
        6 => Color::Rgb(70, 190, 205),
        7 => Color::Rgb(220, 224, 232),
        8 => Color::Rgb(110, 115, 130),
        9 => Color::Rgb(255, 100, 100),
        10 => Color::Rgb(110, 230, 140),
        11 => Color::Rgb(255, 225, 110),
        12 => Color::Rgb(110, 165, 255),
        13 => Color::Rgb(225, 130, 245),
        14 => Color::Rgb(110, 230, 245),
        _ => Color::Rgb(255, 255, 255),
    }
}

fn ansi256(n: u8) -> Color {
    if n < 16 {
        return ansi16(n);
    }
    if n >= 232 {
        let g = 8 + (n - 232) * 10;
        return Color::Rgb(g, g, g);
    }
    let idx = n - 16;
    let r = (idx / 36) * 51;
    let g = ((idx / 6) % 6) * 51;
    let b = (idx % 6) * 51;
    Color::Rgb(r, g, b)
}

fn b64_encode(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    let (chunks, rem) = input.as_chunks::<3>();
    for c in chunks {
        let n = ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | (c[2] as u32);
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(T[((n >> 6) & 63) as usize] as char);
        out.push(T[(n & 63) as usize] as char);
    }
    if rem.len() == 1 {
        let n = (rem[0] as u32) << 16;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push_str("==");
    } else if rem.len() == 2 {
        let n = ((rem[0] as u32) << 16) | ((rem[1] as u32) << 8);
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(T[((n >> 6) & 63) as usize] as char);
        out.push('=');
    }
    out
}

fn b64_decode(input: &str) -> Result<Vec<u8>, String> {
    let mut vals = Vec::with_capacity(input.len());
    let mut pad = 0usize;
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            pad += 1;
            vals.push(0);
            continue;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("bad b64".to_string()),
        };
        vals.push(v);
    }
    let mut out = Vec::new();
    for (idx, c) in vals.as_chunks::<4>().0.iter().enumerate() {
        let n =
            ((c[0] as u32) << 18) | ((c[1] as u32) << 12) | ((c[2] as u32) << 6) | (c[3] as u32);
        let last = (idx + 1) * 4 == vals.len();
        out.push(((n >> 16) & 0xff) as u8);
        if !(last && pad >= 2) {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if !(last && pad >= 1) {
            out.push((n & 0xff) as u8);
        }
    }
    Ok(out)
}

impl VirtualTerm {
    pub fn snapshot(&self, include_spans: bool) -> ScreenSnapshot {
        let mut lines = Vec::with_capacity(self.rows as usize);
        let mut styled_spans = Vec::new();
        for r in 0..self.rows {
            let start = (r as usize) * (self.cols as usize);
            let row_cells = &self.cells[start..start + (self.cols as usize)];
            let mut line = String::with_capacity(self.cols as usize);
            for c in row_cells {
                line.push(c.ch);
            }
            lines.push(line.trim_end().to_string());
            if include_spans {
                let mut col = 0u16;
                while col < self.cols {
                    let cell = row_cells[col as usize];
                    let is_styled = cell.fg != Color::Reset
                        || cell.bg != Color::Reset
                        || cell.bold
                        || cell.dim
                        || cell.reverse
                        || cell.underline;
                    if !is_styled {
                        col += 1;
                        continue;
                    }
                    let span_start = col;
                    let mut text = String::new();
                    while col < self.cols {
                        let c = row_cells[col as usize];
                        if c.fg == cell.fg
                            && c.bg == cell.bg
                            && c.bold == cell.bold
                            && c.dim == cell.dim
                            && c.reverse == cell.reverse
                            && c.underline == cell.underline
                        {
                            text.push(c.ch);
                            col += 1;
                        } else {
                            break;
                        }
                    }
                    styled_spans.push(StyledSpan {
                        row: r,
                        col: span_start,
                        width: col - span_start,
                        text,
                        fg: cell.fg,
                        bg: cell.bg,
                        bold: cell.bold,
                        dim: cell.dim,
                        reverse: cell.reverse,
                        underline: cell.underline,
                    });
                }
            }
        }

        let placements = self
            .placements
            .iter()
            .map(|p| {
                let img = self.images.get(&p.image_id);
                let sw = if p.src_w > 0 {
                    p.src_w
                } else {
                    img.map_or(0, |i| i.width.saturating_sub(p.src_x))
                };
                let sh = if p.src_h > 0 {
                    p.src_h
                } else {
                    img.map_or(0, |i| i.height.saturating_sub(p.src_y))
                };
                let w = if p.cols > 0 {
                    (p.cols as u32) * (self.cell_w as u32)
                } else {
                    sw
                };
                let h = if p.rows > 0 {
                    (p.rows as u32) * (self.cell_h as u32)
                } else {
                    sh
                };
                PlacementSnapshot {
                    image_id: p.image_id,
                    placement_id: p.placement_id,
                    col: p.col,
                    row: p.row,
                    cols: p.cols,
                    rows: p.rows,
                    x: (p.col as u32) * (self.cell_w as u32) + p.offset_x,
                    y: (p.row as u32) * (self.cell_h as u32) + p.offset_y,
                    w,
                    h,
                    z: p.z,
                }
            })
            .collect();

        let mut modes: Vec<u16> = self.modes.iter().copied().collect();
        modes.sort_unstable();

        ScreenSnapshot {
            cols: self.cols,
            rows: self.rows,
            cell_w: self.cell_w,
            cell_h: self.cell_h,
            sync_frame_seq: self.sync_frame_seq,
            in_sync_update: self.in_sync_update,
            bytes_received: self.bytes_received,
            cursor_col: self.cursor_col,
            cursor_row: self.cursor_row,
            cursor_visible: self.cursor_visible,
            alt_screen: self.alt_screen,
            kitty_kbd_level: self.kitty_kbd_level,
            modes,
            lines,
            styled_spans,
            placements,
            kitty_stats: self.kitty_stats.clone(),
            osc52_writes: self.osc52_writes.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_sync_update_frames_and_bytes() {
        let mut vt = VirtualTerm::new(20, 5, 8, 16, TermConfig::default());
        assert_eq!(vt.sync_frame_seq, 0);
        let data = b"\x1b[?2026h\x1b[1;1HHello\x1b[?2026l";
        vt.feed(data);
        assert_eq!(vt.sync_frame_seq, 1);
        assert!(!vt.in_sync_update);
        assert_eq!(vt.bytes_received, data.len());
        let snap = vt.snapshot(true);
        assert_eq!(snap.lines[0], "Hello");
    }

    #[test]
    fn snapshot_captures_styled_spans() {
        let mut vt = VirtualTerm::new(20, 5, 8, 16, TermConfig::default());
        vt.feed(b"\x1b[2;3H\x1b[48;2;245;205;50mAB\x1b[0m");
        let snap = vt.snapshot(true);
        assert_eq!(snap.styled_spans.len(), 1);
        let sp = &snap.styled_spans[0];
        assert_eq!(sp.row, 1);
        assert_eq!(sp.col, 2);
        assert_eq!(sp.width, 2);
        assert_eq!(sp.text, "AB");
        assert_eq!(sp.bg, Color::Rgb(245, 205, 50));
    }
}
