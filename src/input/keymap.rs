use crate::input::commands::{AppContext, CommandId};
use crate::input::mode::Mode;
use crate::term::input::{format_key_sequence, KeyCode, KeyEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingScope {
    Normal,
    NormalWithSelection,
    NormalReaderOverlay,
}

impl BindingScope {
    pub fn matches(self, ctx: &AppContext) -> bool {
        if ctx.mode != Mode::Normal {
            return false;
        }
        match self {
            BindingScope::Normal => true,
            BindingScope::NormalWithSelection => ctx.has_selection,
            BindingScope::NormalReaderOverlay => ctx.reader_overlay_active,
        }
    }

    fn specificity(self) -> u8 {
        match self {
            BindingScope::Normal => 0,
            BindingScope::NormalWithSelection | BindingScope::NormalReaderOverlay => 1,
        }
    }
}

#[derive(Debug, Clone)]
pub struct KeyBinding {
    pub scope: BindingScope,
    pub keys: Vec<KeyEvent>,
    pub command: CommandId,
    pub preset_args: &'static str,
    pub preset_label: &'static str,
    pub accepts_count: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedCommand {
    pub command: CommandId,
    pub args: String,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutInfo {
    pub keys: String,
    pub label: &'static str,
}

pub struct Keymap {
    bindings: Vec<KeyBinding>,
    count: Option<u32>,
    pending: Vec<KeyEvent>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self::defaults()
    }
}

fn bind(
    scope: BindingScope,
    keys: Vec<KeyEvent>,
    command: CommandId,
    preset_args: &'static str,
    preset_label: &'static str,
    accepts_count: bool,
) -> KeyBinding {
    KeyBinding {
        scope,
        keys,
        command,
        preset_args,
        preset_label,
        accepts_count,
    }
}

impl Keymap {
    pub fn defaults() -> Self {
        use BindingScope::{Normal, NormalReaderOverlay, NormalWithSelection};
        let c = KeyEvent::char;
        let ctrl = KeyEvent::ctrl;
        let plain = KeyEvent::plain;

        let bindings = vec![
            // Context-specific overrides
            bind(
                NormalWithSelection,
                vec![c('y')],
                CommandId::YankSelection,
                "",
                "",
                false,
            ),
            bind(
                NormalReaderOverlay,
                vec![plain(KeyCode::Esc)],
                CommandId::ExitReaderOverlay,
                "",
                "",
                false,
            ),
            bind(
                NormalReaderOverlay,
                vec![plain(KeyCode::Tab)],
                CommandId::Reader,
                "text",
                "text",
                false,
            ),
            // Ctrl bindings
            bind(Normal, vec![ctrl('c')], CommandId::Quit, "", "", false),
            bind(
                Normal,
                vec![ctrl('d')],
                CommandId::ScrollHalfPage,
                "down",
                "down",
                false,
            ),
            bind(
                Normal,
                vec![ctrl('u')],
                CommandId::ScrollHalfPage,
                "up",
                "up",
                false,
            ),
            bind(Normal, vec![ctrl('^')], CommandId::TabLast, "", "", false),
            // Multi-key sequences
            bind(
                Normal,
                vec![c('g'), c('g')],
                CommandId::ScrollTop,
                "",
                "",
                false,
            ),
            bind(
                Normal,
                vec![c('g'), c('t')],
                CommandId::TabNext,
                "",
                "",
                false,
            ),
            bind(
                Normal,
                vec![c('g'), c('T')],
                CommandId::TabPrev,
                "",
                "",
                false,
            ),
            bind(
                Normal,
                vec![c('g'), c('i')],
                CommandId::FocusInput,
                "",
                "",
                false,
            ),
            bind(
                Normal,
                vec![c('g'), c('l')],
                CommandId::LinkPicker,
                "",
                "",
                false,
            ),
            bind(
                Normal,
                vec![c('g'), c('O')],
                CommandId::OutlinePicker,
                "",
                "",
                false,
            ),
            bind(
                Normal,
                vec![c('g'), c('r')],
                CommandId::Reader,
                "text",
                "text",
                false,
            ),
            bind(
                Normal,
                vec![c('g'), c('R')],
                CommandId::Reader,
                "html",
                "html",
                false,
            ),
            bind(
                Normal,
                vec![c(']'), c('h')],
                CommandId::JumpHeadingNext,
                "",
                "",
                false,
            ),
            bind(
                Normal,
                vec![c('['), c('h')],
                CommandId::JumpHeadingPrev,
                "",
                "",
                false,
            ),
            bind(
                Normal,
                vec![c('y'), c('y')],
                CommandId::YankUrl,
                "",
                "",
                false,
            ),
            bind(
                Normal,
                vec![c('y'), c('f')],
                CommandId::Hints,
                "yank",
                "yank",
                false,
            ),
            // Single-key Normal bindings
            bind(Normal, vec![c('j')], CommandId::Scroll, "down", "", true),
            bind(Normal, vec![c('k')], CommandId::Scroll, "up", "", true),
            bind(Normal, vec![c('h')], CommandId::Scroll, "left", "", true),
            bind(Normal, vec![c('l')], CommandId::Scroll, "right", "", true),
            bind(Normal, vec![c('d')], CommandId::Hints, "", "", false),
            bind(
                Normal,
                vec![c('D')],
                CommandId::Hints,
                "new-tab",
                "new tab",
                false,
            ),
            bind(
                Normal,
                vec![c('u')],
                CommandId::ScrollHalfPage,
                "up",
                "up",
                false,
            ),
            bind(Normal, vec![c('G')], CommandId::ScrollBottom, "", "", false),
            bind(Normal, vec![c('H')], CommandId::HistoryBack, "", "", false),
            bind(
                Normal,
                vec![c('L')],
                CommandId::HistoryForward,
                "",
                "",
                false,
            ),
            bind(Normal, vec![c('r')], CommandId::Reload, "", "", false),
            bind(
                Normal,
                vec![c('R')],
                CommandId::Reload,
                "hard",
                "hard",
                false,
            ),
            bind(Normal, vec![c('o')], CommandId::Open, "", "", false),
            bind(
                Normal,
                vec![c('O')],
                CommandId::TabNew,
                "--picker",
                "picker",
                false,
            ),
            bind(Normal, vec![c('/')], CommandId::Find, "", "", false),
            bind(Normal, vec![c('?')], CommandId::FindBackward, "", "", false),
            bind(
                Normal,
                vec![c(':')],
                CommandId::OpenCommandPicker,
                "",
                "",
                false,
            ),
            bind(Normal, vec![c('n')], CommandId::FindNext, "", "", false),
            bind(Normal, vec![c('N')], CommandId::FindPrev, "", "", false),
            bind(
                Normal,
                vec![c('p')],
                CommandId::OpenClipboard,
                "",
                "",
                false,
            ),
            bind(
                Normal,
                vec![c('P')],
                CommandId::OpenClipboard,
                "new-tab",
                "new tab",
                false,
            ),
            bind(Normal, vec![c('i')], CommandId::EnterInsert, "", "", false),
            bind(
                Normal,
                vec![c('m')],
                CommandId::JumpToPointer,
                "",
                "",
                false,
            ),
            bind(Normal, vec![c('M')], CommandId::EnterPointer, "", "", false),
            bind(Normal, vec![c('c')], CommandId::JumpToCaret, "", "", false),
            bind(Normal, vec![c('C')], CommandId::EnterCaret, "", "", false),
            bind(Normal, vec![c('v')], CommandId::JumpToVisual, "", "", false),
            bind(
                Normal,
                vec![c('V')],
                CommandId::JumpToVisualLine,
                "",
                "",
                false,
            ),
            bind(Normal, vec![c('f')], CommandId::LinkJump, "", "", false),
            bind(
                Normal,
                vec![c('F')],
                CommandId::LinkJump,
                "new-tab",
                "new tab",
                false,
            ),
            bind(
                Normal,
                vec![c('t')],
                CommandId::TabNew,
                "--picker",
                "picker",
                false,
            ),
            bind(Normal, vec![c('x')], CommandId::TabClose, "", "", false),
            bind(Normal, vec![c('b')], CommandId::EnterBrowser, "", "", false),
            bind(Normal, vec![c('T')], CommandId::TabPicker, "", "", false),
            bind(Normal, vec![c('+')], CommandId::ZoomIn, "", "", false),
            bind(Normal, vec![c('=')], CommandId::ZoomIn, "", "", false),
            bind(Normal, vec![c('-')], CommandId::ZoomOut, "", "", false),
            bind(Normal, vec![c('0')], CommandId::ZoomReset, "", "", false),
        ];

        Self {
            bindings,
            count: None,
            pending: Vec::new(),
        }
    }

    pub fn pending_display(&self) -> String {
        let mut s = String::new();
        if let Some(c) = self.count {
            s.push_str(&c.to_string());
        }
        if !self.pending.is_empty() {
            s.push_str(&format_key_sequence(&self.pending));
        }
        s
    }

    pub fn clear(&mut self) {
        self.count = None;
        self.pending.clear();
    }

    pub fn bindings_for(&self, cmd: CommandId, ctx: &AppContext) -> Vec<ShortcutInfo> {
        self.bindings
            .iter()
            .filter(|b| b.command == cmd && b.scope.matches(ctx))
            .map(|b| ShortcutInfo {
                keys: format_key_sequence(&b.keys),
                label: b.preset_label,
            })
            .collect()
    }

    pub fn handle_key(&mut self, key: &KeyEvent, ctx: &AppContext) -> Option<ResolvedCommand> {
        if key.code == KeyCode::Esc && !self.pending.is_empty() {
            self.clear();
            return None;
        }

        // Accumulate numeric count (leading '0' resolves to ZoomReset, not count).
        if self.pending.is_empty() && !key.mods.ctrl && !key.mods.alt && !key.mods.super_key {
            if let KeyCode::Char(ch) = key.code {
                if ch.is_ascii_digit() && !(ch == '0' && self.count.is_none()) {
                    let digit = (ch as u8 - b'0') as u32;
                    let next = self
                        .count
                        .unwrap_or(0)
                        .saturating_mul(10)
                        .saturating_add(digit)
                        .min(999);
                    self.count = Some(next);
                    return None;
                }
            }
        }

        let mut seq = self.pending.clone();
        seq.push(key.clone());

        let mut best_exact: Option<&KeyBinding> = None;
        let mut has_longer_prefix = false;

        for b in &self.bindings {
            if !b.scope.matches(ctx) || b.keys.len() < seq.len() || b.keys[..seq.len()] != seq[..] {
                continue;
            }
            if b.keys.len() == seq.len() {
                if best_exact.is_none_or(|prev| b.scope.specificity() > prev.scope.specificity()) {
                    best_exact = Some(b);
                }
            } else {
                has_longer_prefix = true;
            }
        }

        // Higher-specificity exact match (e.g. `y` with selection) wins over longer base prefixes.
        if let Some(b) = best_exact {
            if b.scope.specificity() > 0 || !has_longer_prefix {
                let count = if b.accepts_count {
                    self.count.take().unwrap_or(1)
                } else {
                    self.count = None;
                    1
                };
                self.pending.clear();
                return Some(ResolvedCommand {
                    command: b.command,
                    args: b.preset_args.to_string(),
                    count,
                });
            }
        }

        if has_longer_prefix {
            self.pending = seq;
            return None;
        }

        self.clear();
        None
    }
}

#[cfg(test)]
pub const DEFAULT_SEARCH_ENGINE: &str = "https://duckduckgo.com/?q={}";

#[cfg(test)]
pub fn normalize_url(raw: &str) -> String {
    normalize_url_with(raw, DEFAULT_SEARCH_ENGINE)
}

pub fn normalize_url_with(raw: &str, search_engine: &str) -> String {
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
    let encoded = percent_encode(trimmed);
    search_engine.replace("{}", &encoded)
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
        KeyEvent::char(c)
    }

    #[test]
    fn keymap_counts_sequences_and_context_overrides() {
        let mut km = Keymap::default();
        let ctx = AppContext::default();

        assert_eq!(km.handle_key(&ch('5'), &ctx), None);
        assert_eq!(km.pending_display(), "5");
        assert_eq!(
            km.handle_key(&ch('j'), &ctx),
            Some(ResolvedCommand {
                command: CommandId::Scroll,
                args: "down".into(),
                count: 5,
            })
        );

        assert_eq!(km.handle_key(&ch('g'), &ctx), None);
        assert_eq!(
            km.handle_key(&ch('g'), &ctx),
            Some(ResolvedCommand {
                command: CommandId::ScrollTop,
                args: String::new(),
                count: 1,
            })
        );

        assert_eq!(km.handle_key(&ch('y'), &ctx), None);
        assert_eq!(
            km.handle_key(&ch('y'), &ctx),
            Some(ResolvedCommand {
                command: CommandId::YankUrl,
                args: String::new(),
                count: 1,
            })
        );

        let sel_ctx = AppContext {
            has_selection: true,
            ..ctx
        };
        assert_eq!(
            km.handle_key(&ch('y'), &sel_ctx),
            Some(ResolvedCommand {
                command: CommandId::YankSelection,
                args: String::new(),
                count: 1,
            })
        );

        let reader_ctx = AppContext {
            reader_overlay_active: true,
            ..ctx
        };
        assert_eq!(
            km.handle_key(&KeyEvent::plain(KeyCode::Esc), &reader_ctx),
            Some(ResolvedCommand {
                command: CommandId::ExitReaderOverlay,
                args: String::new(),
                count: 1,
            })
        );
        assert_eq!(
            km.handle_key(&KeyEvent::plain(KeyCode::Tab), &reader_ctx),
            Some(ResolvedCommand {
                command: CommandId::Reader,
                args: "text".into(),
                count: 1,
            })
        );

        let shift_esc = KeyEvent {
            code: KeyCode::Esc,
            mods: Modifiers {
                shift: true,
                ..Default::default()
            },
        };
        assert_eq!(km.handle_key(&shift_esc, &ctx), None);
    }

    #[test]
    fn bindings_for_returns_active_shortcuts() {
        let km = Keymap::default();
        let ctx = AppContext::default();
        let reader_shortcuts = km.bindings_for(CommandId::Reader, &ctx);
        assert_eq!(
            reader_shortcuts,
            vec![
                ShortcutInfo {
                    keys: "gr".into(),
                    label: "text",
                },
                ShortcutInfo {
                    keys: "gR".into(),
                    label: "html",
                },
            ]
        );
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
