use crate::term::input::{KeyCode, KeyEvent};
use crate::ui::prompt::PromptKind;

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Action {
    None,
    Quit,
    Scroll { dx: i32, dy: i32 },
    ScrollHalfPage { down: bool },
    ScrollTop,
    ScrollBottom,
    HistoryBack,
    HistoryForward,
    Reload { bypass_cache: bool },
    OpenPrompt(PromptKind),
    FindNext { backward: bool },
    YankUrl,
    YankSelection,
    OpenClipboard { new_tab: bool },
    EnterInsert,
    EnterBrowser,
    ExitToNormal { blur: bool },
    NewTabPrompt,
    CloseTab,
    NextTab,
    PrevTab,
    LastTab,
    OpenTabPicker,
    StartHints { new_tab: bool, yank: bool },
    FocusInput,
    OpenLinkPicker,
    OpenOutlinePicker,
    JumpHeading { backward: bool },
    JumpToLink { new_tab: bool },
    JumpToCaret,
    JumpToVisual,
    ToggleReaderOverlay,
    OpenTextReader,
    EnterVisual,
    EnterCaret,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ForwardKeyToChrome(KeyEvent),
}

#[derive(Default)]
pub struct NormalKeymap {
    count: Option<u32>,
    pending: Option<char>,
}

impl NormalKeymap {
    pub fn pending_display(&self) -> String {
        let mut s = String::new();
        if let Some(c) = self.count {
            s.push_str(&c.to_string());
        }
        if let Some(p) = self.pending {
            s.push(p);
        }
        s
    }

    pub fn clear(&mut self) {
        self.count = None;
        self.pending = None;
    }

    #[allow(dead_code)]
    pub fn handle_key(&mut self, key: &KeyEvent) -> Action {
        self.handle_key_with_selection(key, false)
    }

    pub fn handle_key_with_selection(&mut self, key: &KeyEvent, has_selection: bool) -> Action {
        if key.code == KeyCode::Esc {
            self.clear();
            return Action::None;
        }

        if key.mods.ctrl && !key.mods.alt {
            self.clear();
            return match key.code {
                KeyCode::Char('c') => Action::Quit,
                KeyCode::Char('d') => Action::ScrollHalfPage { down: true },
                KeyCode::Char('u') => Action::ScrollHalfPage { down: false },
                KeyCode::Char('^') => Action::LastTab,
                _ => Action::None,
            };
        }

        let KeyCode::Char(ch) = key.code else {
            self.clear();
            return Action::None;
        };

        if has_selection
            && self.pending.is_none()
            && self.count.is_none()
            && !key.mods.alt
            && ch == 'y'
        {
            return Action::YankSelection;
        }

        // Accumulate numeric count (leading '0' is ZoomReset, not count).
        if self.pending.is_none() && ch.is_ascii_digit() {
            if ch == '0' && self.count.is_none() {
                return Action::ZoomReset;
            }
            let digit = (ch as u8 - b'0') as u32;
            let next = self
                .count
                .unwrap_or(0)
                .saturating_mul(10)
                .saturating_add(digit)
                .min(999);
            self.count = Some(next);
            return Action::None;
        }

        let count = self.count.take().unwrap_or(1) as i32;

        if let Some(prefix) = self.pending.take() {
            return match (prefix, ch) {
                ('g', 'g') => Action::ScrollTop,
                ('g', 't') => Action::NextTab,
                ('g', 'T') => Action::PrevTab,
                ('g', 'i') => Action::FocusInput,
                ('g', 'l') => Action::OpenLinkPicker,
                ('g', 'O') => Action::OpenOutlinePicker,
                ('g', 'r') => Action::OpenTextReader,
                ('g', 'R') => Action::ToggleReaderOverlay,
                (']', 'h') => Action::JumpHeading { backward: false },
                ('[', 'h') => Action::JumpHeading { backward: true },
                ('y', 'y') => Action::YankUrl,
                ('y', 'f') => Action::StartHints {
                    new_tab: false,
                    yank: true,
                },
                _ => Action::None,
            };
        }

        match ch {
            'g' | 'y' | '[' | ']' => {
                self.pending = Some(ch);
                if count > 1 {
                    self.count = Some(count as u32);
                }
                Action::None
            }
            'j' => Action::Scroll {
                dx: 0,
                dy: 80 * count,
            },
            'k' => Action::Scroll {
                dx: 0,
                dy: -80 * count,
            },
            'h' => Action::Scroll {
                dx: -80 * count,
                dy: 0,
            },
            'l' => Action::Scroll {
                dx: 80 * count,
                dy: 0,
            },
            'd' => Action::StartHints {
                new_tab: false,
                yank: false,
            },
            'D' => Action::StartHints {
                new_tab: true,
                yank: false,
            },
            'u' => Action::ScrollHalfPage { down: false },
            'G' => Action::ScrollBottom,
            'H' => Action::HistoryBack,
            'L' => Action::HistoryForward,
            'r' => Action::Reload {
                bypass_cache: false,
            },
            'R' => Action::Reload { bypass_cache: true },
            'o' => Action::OpenPrompt(PromptKind::OpenCurrent),
            'O' => Action::OpenPrompt(PromptKind::OpenNewTab),
            '/' => Action::OpenPrompt(PromptKind::FindForward),
            '?' => Action::OpenPrompt(PromptKind::FindBackward),
            ':' => Action::OpenPrompt(PromptKind::Command),
            'n' => Action::FindNext { backward: false },
            'N' => Action::FindNext { backward: true },
            'p' => Action::OpenClipboard { new_tab: false },
            'P' => Action::OpenClipboard { new_tab: true },
            'i' => Action::EnterInsert,
            'v' => Action::JumpToVisual,
            'V' => Action::EnterVisual,
            'c' => Action::JumpToCaret,
            'C' => Action::EnterCaret,
            'f' => Action::JumpToLink { new_tab: false },
            'F' => Action::JumpToLink { new_tab: true },
            't' => Action::NewTabPrompt,
            'x' => Action::CloseTab,
            'b' => Action::EnterBrowser,
            'T' => Action::OpenTabPicker,
            '+' | '=' => Action::ZoomIn,
            '-' => Action::ZoomOut,
            _ => Action::None,
        }
    }
}

pub fn normalize_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "about:blank".to_string();
    }
    for scheme in ["http://", "https://", "file://", "about:", "data:"] {
        if trimmed.starts_with(scheme) {
            return trimmed.to_string();
        }
    }
    if !trimmed.contains(char::is_whitespace) {
        let host_part = trimmed.split('/').next().unwrap_or(trimmed);
        if host_part == "localhost"
            || host_part.starts_with("localhost:")
            || host_part.starts_with("127.")
            || host_part.starts_with("[::1]")
        {
            return format!("http://{trimmed}");
        }
        if host_part.contains('.') {
            return format!("https://{trimmed}");
        }
    }
    format!("https://duckduckgo.com/?q={}", percent_encode(trimmed))
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::input::Modifiers;

    fn ch(c: char) -> KeyEvent {
        KeyEvent {
            code: KeyCode::Char(c),
            mods: Modifiers::default(),
        }
    }

    #[test]
    fn normal_keymap_counts_and_sequences() {
        let mut km = NormalKeymap::default();
        assert_eq!(km.handle_key(&ch('5')), Action::None);
        assert_eq!(km.pending_display(), "5");
        assert_eq!(km.handle_key(&ch('j')), Action::Scroll { dx: 0, dy: 400 });

        assert_eq!(km.handle_key(&ch('g')), Action::None);
        assert_eq!(km.handle_key(&ch('g')), Action::ScrollTop);

        assert_eq!(km.handle_key(&ch('y')), Action::None);
        assert_eq!(km.handle_key(&ch('y')), Action::YankUrl);

        assert_eq!(
            km.handle_key_with_selection(&ch('y'), true),
            Action::YankSelection
        );
        assert_eq!(km.handle_key_with_selection(&ch('y'), false), Action::None);
        assert_eq!(
            km.handle_key_with_selection(&ch('f'), false),
            Action::StartHints {
                new_tab: false,
                yank: true
            }
        );
    }

    #[test]
    fn browser_mode_uses_b_only_and_tab_picker_uses_t() {
        let mut km = NormalKeymap::default();
        assert_eq!(km.handle_key(&ch('b')), Action::EnterBrowser);
        assert_eq!(
            km.handle_key(&ch('f')),
            Action::JumpToLink { new_tab: false }
        );
        assert_eq!(
            km.handle_key(&ch('F')),
            Action::JumpToLink { new_tab: true }
        );
        assert_eq!(
            km.handle_key(&ch('d')),
            Action::StartHints {
                new_tab: false,
                yank: false
            }
        );
        assert_eq!(
            km.handle_key(&ch('D')),
            Action::StartHints {
                new_tab: true,
                yank: false
            }
        );
        assert_eq!(km.handle_key(&ch('v')), Action::JumpToVisual);
        assert_eq!(km.handle_key(&ch('V')), Action::EnterVisual);
        assert_eq!(km.handle_key(&ch('c')), Action::JumpToCaret);
        assert_eq!(km.handle_key(&ch('C')), Action::EnterCaret);
        assert_eq!(km.handle_key(&ch('T')), Action::OpenTabPicker);
        assert_eq!(km.handle_key(&ch('g')), Action::None);
        assert_eq!(km.handle_key(&ch('r')), Action::OpenTextReader);
        assert_eq!(km.handle_key(&ch('g')), Action::None);
        assert_eq!(km.handle_key(&ch('R')), Action::ToggleReaderOverlay);

        let shift_esc = KeyEvent {
            code: KeyCode::Esc,
            mods: Modifiers {
                shift: true,
                ..Default::default()
            },
        };
        assert_eq!(km.handle_key(&shift_esc), Action::None);

        let ctrl_bracket = KeyEvent {
            code: KeyCode::Char(']'),
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        };
        assert_eq!(km.handle_key(&ctrl_bracket), Action::None);
    }

    #[test]
    fn normalizes_urls_and_search_queries() {
        assert_eq!(normalize_url("https://example.com"), "https://example.com");
        assert_eq!(
            normalize_url("example.com/docs"),
            "https://example.com/docs"
        );
        assert_eq!(normalize_url("localhost:3000"), "http://localhost:3000");
        assert_eq!(
            normalize_url("rust ratatui"),
            "https://duckduckgo.com/?q=rust+ratatui"
        );
    }
}
