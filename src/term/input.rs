use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
    pub super_key: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum KeyCode {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Delete,
    Esc,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeyEvent {
    pub code: KeyCode,
    pub mods: Modifiers,
}

impl KeyEvent {
    pub const fn plain(code: KeyCode) -> Self {
        Self {
            code,
            mods: Modifiers {
                shift: false,
                alt: false,
                ctrl: false,
                super_key: false,
            },
        }
    }

    pub const fn char(c: char) -> Self {
        Self::plain(KeyCode::Char(c))
    }

    pub const fn ctrl(c: char) -> Self {
        Self {
            code: KeyCode::Char(c),
            mods: Modifiers {
                shift: false,
                alt: false,
                ctrl: true,
                super_key: false,
            },
        }
    }

    pub fn canonical(&self) -> Self {
        let mut mods = self.mods;
        let mut code = self.code.clone();
        if matches!(code, KeyCode::Char(_)) && !mods.ctrl && !mods.alt && !mods.super_key {
            mods.shift = false;
        }
        if mods.ctrl && !mods.shift {
            if let KeyCode::Char(c) = code {
                if c.is_ascii_uppercase() {
                    code = KeyCode::Char(c.to_ascii_lowercase());
                }
            }
        }
        Self { code, mods }
    }

    pub fn display_notation(&self) -> String {
        let key = match self.code {
            KeyCode::Char(' ') => "Space".to_string(),
            KeyCode::Char(c) => c.to_string(),
            KeyCode::Enter => "Enter".to_string(),
            KeyCode::Tab => "Tab".to_string(),
            KeyCode::Backspace => "BS".to_string(),
            KeyCode::Delete => "Del".to_string(),
            KeyCode::Esc => "Esc".to_string(),
            KeyCode::Up => "Up".to_string(),
            KeyCode::Down => "Down".to_string(),
            KeyCode::Left => "Left".to_string(),
            KeyCode::Right => "Right".to_string(),
            KeyCode::Home => "Home".to_string(),
            KeyCode::End => "End".to_string(),
            KeyCode::PageUp => "PgUp".to_string(),
            KeyCode::PageDown => "PgDn".to_string(),
        };
        let mut out = String::new();
        if self.mods.ctrl {
            out.push_str("Ctrl-");
        }
        if self.mods.alt {
            out.push_str("Alt-");
        }
        if self.mods.super_key {
            out.push_str("Super-");
        }
        if self.mods.shift && !matches!(self.code, KeyCode::Char(_)) {
            out.push_str("Shift-");
        }
        out.push_str(&key);
        out
    }
}

pub fn format_key_sequence(keys: &[KeyEvent]) -> String {
    let mut out = String::new();
    let mut prev_plain_char = false;
    for k in keys {
        let is_plain_char = matches!(k.code, KeyCode::Char(c) if c != ' ')
            && !k.mods.ctrl
            && !k.mods.alt
            && !k.mods.super_key;
        if !out.is_empty() && !(prev_plain_char && is_plain_char) {
            out.push(' ');
        }
        out.push_str(&k.display_notation());
        prev_plain_char = is_plain_char;
    }
    out
}

pub fn parse_key_sequence(raw: &str) -> Result<Vec<KeyEvent>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("key sequence must not be empty".to_string());
    }
    let mut keys = Vec::new();
    for token in trimmed.split_ascii_whitespace() {
        parse_key_token(token, &mut keys)?;
    }
    Ok(keys)
}

fn parse_modifiers(token: &str) -> Result<(Modifiers, &str, bool), String> {
    let mut mods = Modifiers::default();
    let mut rest = token;
    let mut saw_mod = false;
    while let Some((prefix, next)) = rest.split_once('-') {
        match prefix.to_ascii_lowercase().as_str() {
            "ctrl" if !mods.ctrl => mods.ctrl = true,
            "alt" if !mods.alt => mods.alt = true,
            "super" if !mods.super_key => mods.super_key = true,
            "shift" if !mods.shift => mods.shift = true,
            "ctrl" | "alt" | "super" | "shift" => {
                return Err(format!("duplicate {prefix}- modifier in key {token:?}"));
            }
            _ => break,
        }
        saw_mod = true;
        rest = next;
    }
    Ok((mods, rest, saw_mod))
}

fn parse_key_token(token: &str, out: &mut Vec<KeyEvent>) -> Result<(), String> {
    let (mods, rest, saw_mod) = parse_modifiers(token)?;
    if rest.is_empty() {
        return Err(format!("missing key after modifier in {token:?}"));
    }
    if let Some(code) = parse_named_key(rest) {
        out.push(KeyEvent { code, mods }.canonical());
        return Ok(());
    }
    if saw_mod {
        let mut chars = rest.chars();
        let ch = chars
            .next()
            .ok_or_else(|| format!("missing key after modifier in {token:?}"))?;
        if chars.next().is_some() {
            return Err(format!("invalid key token {token:?}"));
        }
        out.push(
            KeyEvent {
                code: KeyCode::Char(ch),
                mods,
            }
            .canonical(),
        );
        return Ok(());
    }
    for ch in rest.chars() {
        out.push(KeyEvent::char(ch).canonical());
    }
    Ok(())
}

fn parse_named_key(s: &str) -> Option<KeyCode> {
    match s.to_ascii_lowercase().as_str() {
        "space" => Some(KeyCode::Char(' ')),
        "enter" | "return" => Some(KeyCode::Enter),
        "tab" => Some(KeyCode::Tab),
        "bs" | "backspace" => Some(KeyCode::Backspace),
        "del" | "delete" => Some(KeyCode::Delete),
        "esc" | "escape" => Some(KeyCode::Esc),
        "up" => Some(KeyCode::Up),
        "down" => Some(KeyCode::Down),
        "left" => Some(KeyCode::Left),
        "right" => Some(KeyCode::Right),
        "home" => Some(KeyCode::Home),
        "end" => Some(KeyCode::End),
        "pgup" | "pageup" => Some(KeyCode::PageUp),
        "pgdn" | "pagedown" => Some(KeyCode::PageDown),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseKind {
    Down(u8),
    Up(u8),
    /// Motion event carrying the CDP `buttons` bitmask (1=left, 2=right, 4=middle, 0=none).
    Move(u8),
    WheelUp,
    WheelDown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MouseEvent {
    pub kind: MouseKind,
    pub x: u16,
    pub y: u16,
    pub mods: Modifiers,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermEvent {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Paste(String),
    Focus(bool),
    ClipboardRead(String),
}

#[derive(Debug, Clone)]
enum State {
    Ground,
    Esc,
    Csi(Vec<u8>),
    Osc { buf: Vec<u8>, saw_esc: bool },
    IgnoreUntilSt { saw_esc: bool },
    Paste(Vec<u8>),
}

pub struct InputParser {
    state: State,
    utf8: Vec<u8>,
}

impl InputParser {
    pub fn new() -> Self {
        Self {
            state: State::Ground,
            utf8: Vec::new(),
        }
    }

    pub fn has_pending_esc(&self) -> bool {
        matches!(self.state, State::Esc)
    }

    pub fn flush_esc(&mut self) -> Option<TermEvent> {
        if matches!(self.state, State::Esc) {
            self.state = State::Ground;
            Some(TermEvent::Key(KeyEvent {
                code: KeyCode::Esc,
                mods: Modifiers::default(),
            }))
        } else {
            None
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<TermEvent> {
        let mut out = Vec::new();
        for &b in bytes {
            let state = std::mem::replace(&mut self.state, State::Ground);
            match state {
                State::Ground => self.handle_ground(b, &mut out),
                State::Esc => self.handle_esc(b, &mut out),
                State::Csi(mut buf) => {
                    if (0x40..=0x7e).contains(&b) {
                        self.handle_csi(&buf, b, &mut out);
                    } else {
                        buf.push(b);
                        self.state = State::Csi(buf);
                    }
                }
                State::Osc { mut buf, saw_esc } => {
                    if saw_esc {
                        if b == b'\\' {
                            self.handle_osc(&buf, &mut out);
                        } else {
                            buf.push(0x1b);
                            buf.push(b);
                            self.state = State::Osc {
                                buf,
                                saw_esc: false,
                            };
                        }
                    } else if b == 0x07 {
                        self.handle_osc(&buf, &mut out);
                    } else if b == 0x1b {
                        self.state = State::Osc { buf, saw_esc: true };
                    } else {
                        buf.push(b);
                        self.state = State::Osc {
                            buf,
                            saw_esc: false,
                        };
                    }
                }
                State::IgnoreUntilSt { saw_esc } => {
                    if !(saw_esc && b == b'\\') {
                        self.state = State::IgnoreUntilSt { saw_esc: b == 0x1b };
                    }
                }
                State::Paste(mut buf) => {
                    buf.push(b);
                    if buf.ends_with(b"\x1b[201~") {
                        let len = buf.len() - 6;
                        let text = String::from_utf8_lossy(&buf[..len]).into_owned();
                        out.push(TermEvent::Paste(text));
                    } else {
                        self.state = State::Paste(buf);
                    }
                }
            }
        }
        out
    }

    fn handle_esc(&mut self, b: u8, out: &mut Vec<TermEvent>) {
        match b {
            b'[' => self.state = State::Csi(Vec::new()),
            b']' => {
                self.state = State::Osc {
                    buf: Vec::new(),
                    saw_esc: false,
                }
            }
            b'_' | b'P' => self.state = State::IgnoreUntilSt { saw_esc: false },
            0x1b => {
                out.push(TermEvent::Key(KeyEvent {
                    code: KeyCode::Esc,
                    mods: Modifiers::default(),
                }));
                self.state = State::Esc;
            }
            b'\r' | b'\n' => {
                out.push(TermEvent::Key(KeyEvent {
                    code: KeyCode::Enter,
                    mods: Modifiers {
                        alt: true,
                        ..Default::default()
                    },
                }));
            }
            b if (0x20..0x7f).contains(&b) => {
                out.push(TermEvent::Key(KeyEvent {
                    code: KeyCode::Char(b as char),
                    mods: Modifiers {
                        alt: true,
                        ..Default::default()
                    },
                }));
            }
            _ => {}
        }
    }

    fn handle_ground(&mut self, b: u8, out: &mut Vec<TermEvent>) {
        match b {
            0x1b => self.state = State::Esc,
            b'\r' | b'\n' => out.push(TermEvent::Key(KeyEvent {
                code: KeyCode::Enter,
                mods: Modifiers::default(),
            })),
            b'\t' => out.push(TermEvent::Key(KeyEvent {
                code: KeyCode::Tab,
                mods: Modifiers::default(),
            })),
            0x7f | 0x08 => out.push(TermEvent::Key(KeyEvent {
                code: KeyCode::Backspace,
                mods: Modifiers::default(),
            })),
            // Ctrl-] (0x1d)
            0x1d => out.push(TermEvent::Key(KeyEvent {
                code: KeyCode::Char(']'),
                mods: Modifiers {
                    ctrl: true,
                    ..Default::default()
                },
            })),
            // Ctrl-^ (0x1e)
            0x1e => out.push(TermEvent::Key(KeyEvent {
                code: KeyCode::Char('^'),
                mods: Modifiers {
                    ctrl: true,
                    ..Default::default()
                },
            })),
            1..=26 => {
                let ch = (b'a' + (b - 1)) as char;
                out.push(TermEvent::Key(KeyEvent {
                    code: KeyCode::Char(ch),
                    mods: Modifiers {
                        ctrl: true,
                        ..Default::default()
                    },
                }));
            }
            0x20..=0x7e => out.push(TermEvent::Key(KeyEvent {
                code: KeyCode::Char(b as char),
                mods: Modifiers::default(),
            })),
            0x80..=0xff => {
                self.utf8.push(b);
                if let Ok(s) = std::str::from_utf8(&self.utf8) {
                    let chars: Vec<char> = s.chars().collect();
                    self.utf8.clear();
                    for ch in chars {
                        out.push(TermEvent::Key(KeyEvent {
                            code: KeyCode::Char(ch),
                            mods: Modifiers::default(),
                        }));
                    }
                } else if self.utf8.len() >= 4 {
                    self.utf8.clear();
                }
            }
            _ => {}
        }
    }

    fn handle_csi(&mut self, raw: &[u8], final_byte: u8, out: &mut Vec<TermEvent>) {
        let s = String::from_utf8_lossy(raw);
        if final_byte == b'I' && s.is_empty() {
            out.push(TermEvent::Focus(true));
            return;
        }
        if final_byte == b'O' && s.is_empty() {
            out.push(TermEvent::Focus(false));
            return;
        }
        if final_byte == b'~' && s == "200" {
            self.state = State::Paste(Vec::new());
            return;
        }
        if (final_byte == b'M' || final_byte == b'm') && s.starts_with('<') {
            if let Some(ev) = parse_sgr_mouse(&s[1..], final_byte == b'm') {
                out.push(TermEvent::Mouse(ev));
            }
            return;
        }
        if final_byte == b'u' {
            if let Some(ev) = parse_kitty_key(&s) {
                out.push(TermEvent::Key(ev));
            }
            return;
        }

        if final_byte == b'~' {
            if let Some(ev) = parse_modify_other_keys(&s) {
                out.push(TermEvent::Key(ev));
                return;
            }
        }

        let mods = parse_csi_mods(&s);
        let code = match final_byte {
            b'A' => Some(KeyCode::Up),
            b'B' => Some(KeyCode::Down),
            b'C' => Some(KeyCode::Right),
            b'D' => Some(KeyCode::Left),
            b'H' => Some(KeyCode::Home),
            b'F' => Some(KeyCode::End),
            b'~' => match s.split(';').next().unwrap_or("") {
                "1" | "7" => Some(KeyCode::Home),
                "3" => Some(KeyCode::Delete),
                "4" | "8" => Some(KeyCode::End),
                "5" => Some(KeyCode::PageUp),
                "6" => Some(KeyCode::PageDown),
                _ => None,
            },
            _ => None,
        };
        if let Some(code) = code {
            out.push(TermEvent::Key(KeyEvent { code, mods }));
        }
    }

    fn handle_osc(&mut self, buf: &[u8], out: &mut Vec<TermEvent>) {
        let s = String::from_utf8_lossy(buf);
        if let Some(rest) = s.strip_prefix("52;") {
            if let Some((_sel, b64)) = rest.split_once(';') {
                let cleaned: String = b64.chars().filter(|c| !c.is_ascii_whitespace()).collect();
                if let Ok(bytes) = BASE64.decode(cleaned) {
                    out.push(TermEvent::ClipboardRead(
                        String::from_utf8_lossy(&bytes).into_owned(),
                    ));
                }
            }
        }
    }
}

fn decode_kitty_mods(m: u32) -> Modifiers {
    let bits = m.saturating_sub(1);
    Modifiers {
        shift: bits & 1 != 0,
        alt: bits & 2 != 0,
        ctrl: bits & 4 != 0,
        super_key: bits & 8 != 0,
    }
}

fn parse_csi_mods(s: &str) -> Modifiers {
    s.split(';')
        .nth(1)
        .and_then(|p| p.split(':').next())
        .and_then(|p| p.parse::<u32>().ok())
        .map(decode_kitty_mods)
        .unwrap_or_default()
}

fn parse_modify_other_keys(s: &str) -> Option<KeyEvent> {
    let mut parts = s.split(';');
    if parts.next()? != "27" {
        return None;
    }
    let m: u32 = parts.next()?.parse().ok()?;
    let cp: u32 = parts.next()?.parse().ok()?;
    let mods = decode_kitty_mods(m);
    let code = match cp {
        27 => KeyCode::Esc,
        13 => KeyCode::Enter,
        9 => KeyCode::Tab,
        127 | 8 => KeyCode::Backspace,
        _ => KeyCode::Char(char::from_u32(cp)?),
    };
    Some(KeyEvent { code, mods })
}

fn parse_kitty_key(s: &str) -> Option<KeyEvent> {
    let mut parts = s.split(';');
    let key_part = parts.next()?;
    let mod_part = parts.next();

    let mut key_subs = key_part.split(':');
    let base_cp: u32 = key_subs.next()?.parse().ok()?;
    let shifted_cp: Option<u32> = key_subs.next().and_then(|v| v.parse().ok());

    let mut mods = Modifiers::default();
    if let Some(mp) = mod_part {
        let mut mp_subs = mp.split(':');
        if let Some(m) = mp_subs.next().and_then(|v| v.parse::<u32>().ok()) {
            mods = decode_kitty_mods(m);
        }
        // Ignore key release events (event_type == 3).
        if mp_subs.next() == Some("3") {
            return None;
        }
    }

    let code = match base_cp {
        27 => KeyCode::Esc,
        13 => KeyCode::Enter,
        9 => KeyCode::Tab,
        127 => KeyCode::Backspace,
        _ => {
            let shift_only = mods.shift && !mods.ctrl && !mods.alt;
            let cp = if shift_only {
                shifted_cp.unwrap_or(base_cp)
            } else {
                base_cp
            };
            let mut ch = char::from_u32(cp)?;
            if shift_only && shifted_cp.is_none() && ch.is_ascii_lowercase() {
                ch = ch.to_ascii_uppercase();
            }
            KeyCode::Char(ch)
        }
    };
    Some(KeyEvent { code, mods })
}

fn parse_sgr_mouse(s: &str, release: bool) -> Option<MouseEvent> {
    let mut parts = s.split(';');
    let cb: u16 = parts.next()?.parse().ok()?;
    let x: u16 = parts.next()?.parse().ok()?;
    let y: u16 = parts.next()?.parse().ok()?;
    let mods = Modifiers {
        shift: cb & 4 != 0,
        alt: cb & 8 != 0,
        ctrl: cb & 16 != 0,
        super_key: false,
    };
    if cb & 128 != 0 {
        return None;
    }
    let kind = if cb & 64 != 0 {
        if cb & 2 != 0 {
            return None;
        }
        if cb & 1 == 0 {
            MouseKind::WheelUp
        } else {
            MouseKind::WheelDown
        }
    } else if cb & 32 != 0 {
        let buttons = match cb & 3 {
            0 => 1,
            1 => 4,
            2 => 2,
            _ => 0,
        };
        MouseKind::Move(buttons)
    } else if release {
        MouseKind::Up((cb & 3) as u8)
    } else {
        MouseKind::Down((cb & 3) as u8)
    };
    Some(MouseEvent { kind, x, y, mods })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kitty_kbd_and_lone_esc_timeout() {
        let mut p = InputParser::new();
        // Shift+Esc in Kitty protocol: CSI 27;2u
        let evs = p.feed(b"\x1b[27;2u");
        assert_eq!(
            evs,
            vec![TermEvent::Key(KeyEvent {
                code: KeyCode::Esc,
                mods: Modifiers {
                    shift: true,
                    ..Default::default()
                }
            })]
        );

        // Shift+Enter in Kitty protocol (CSI 13;2u) and xterm modifyOtherKeys (CSI 27;2;13~)
        assert_eq!(
            p.feed(b"\x1b[13;2u"),
            vec![TermEvent::Key(KeyEvent {
                code: KeyCode::Enter,
                mods: Modifiers {
                    shift: true,
                    ..Default::default()
                }
            })]
        );
        assert_eq!(
            p.feed(b"\x1b[27;2;13~"),
            vec![TermEvent::Key(KeyEvent {
                code: KeyCode::Enter,
                mods: Modifiers {
                    shift: true,
                    ..Default::default()
                }
            })]
        );
        // Alt+Enter (ESC CR)
        assert_eq!(
            p.feed(b"\x1b\r"),
            vec![TermEvent::Key(KeyEvent {
                code: KeyCode::Enter,
                mods: Modifiers {
                    alt: true,
                    ..Default::default()
                }
            })]
        );

        // Lone Esc waits for flush_esc()
        assert!(p.feed(b"\x1b").is_empty());
        assert!(p.has_pending_esc());
        assert_eq!(
            p.flush_esc(),
            Some(TermEvent::Key(KeyEvent {
                code: KeyCode::Esc,
                mods: Modifiers::default()
            }))
        );
    }

    #[test]
    fn parses_sgr_mouse_paste_and_osc52() {
        let mut p = InputParser::new();
        let evs = p.feed(b"\x1b[<0;12;5M\x1b[200~hello world\x1b[201~\x1b]52;c;aGk=\x1b\\");
        assert_eq!(evs.len(), 3);
        assert!(matches!(
            evs[0],
            TermEvent::Mouse(MouseEvent {
                kind: MouseKind::Down(0),
                x: 12,
                y: 5,
                ..
            })
        ));
        assert_eq!(evs[1], TermEvent::Paste("hello world".to_string()));
        assert_eq!(evs[2], TermEvent::ClipboardRead("hi".to_string()));
    }

    #[test]
    fn parses_sgr_mouse_drag_and_hover() {
        let mut p = InputParser::new();
        let evs = p.feed(b"\x1b[<32;100;200M\x1b[<35;150;250M");
        assert_eq!(evs.len(), 2);
        assert!(matches!(
            evs[0],
            TermEvent::Mouse(MouseEvent {
                kind: MouseKind::Move(1),
                x: 100,
                y: 200,
                ..
            })
        ));
        assert!(matches!(
            evs[1],
            TermEvent::Mouse(MouseEvent {
                kind: MouseKind::Move(0),
                x: 150,
                y: 250,
                ..
            })
        ));
    }

    #[test]
    fn parses_right_click_and_ignores_extra_buttons_and_hwheel() {
        let mut p = InputParser::new();
        let evs = p.feed(b"\x1b[<2;10;20M\x1b[<2;10;20m");
        assert_eq!(evs.len(), 2);
        assert!(matches!(
            evs[0],
            TermEvent::Mouse(MouseEvent {
                kind: MouseKind::Down(2),
                x: 10,
                y: 20,
                ..
            })
        ));
        assert!(matches!(
            evs[1],
            TermEvent::Mouse(MouseEvent {
                kind: MouseKind::Up(2),
                x: 10,
                y: 20,
                ..
            })
        ));

        assert!(p.feed(b"\x1b[<128;10;20M\x1b[<66;10;20M").is_empty());
    }

    #[test]
    fn parses_key_sequences_and_canonicalizes_shift_and_ctrl() {
        assert_eq!(parse_key_sequence("j").unwrap(), vec![KeyEvent::char('j')]);
        assert_eq!(
            parse_key_sequence("gg").unwrap(),
            vec![KeyEvent::char('g'), KeyEvent::char('g')]
        );
        assert_eq!(
            parse_key_sequence("Ctrl-d").unwrap(),
            vec![KeyEvent::ctrl('d')]
        );
        assert_eq!(
            parse_key_sequence("Ctrl-G").unwrap(),
            vec![KeyEvent::ctrl('g')]
        );
        assert_eq!(
            parse_key_sequence("Shift-Enter").unwrap(),
            vec![KeyEvent {
                code: KeyCode::Enter,
                mods: Modifiers {
                    shift: true,
                    ..Default::default()
                },
            }]
        );
        assert_eq!(
            KeyEvent {
                code: KeyCode::Char('G'),
                mods: Modifiers {
                    shift: true,
                    ..Default::default()
                },
            }
            .canonical(),
            KeyEvent::char('G')
        );
        assert!(parse_key_sequence("").is_err());
        assert!(parse_key_sequence("Ctrl-").is_err());
    }
}
