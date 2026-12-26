use std::collections::BTreeMap;

use crate::config::{KeyBindingValue, KeysConfig};
pub use crate::input::commands::BindingScope;
use crate::input::commands::{parse_command_for_scope, AppContext, CommandId};
use crate::term::input::{format_key_sequence, parse_key_sequence, KeyCode, KeyEvent, Modifiers};

#[derive(Debug, Clone)]
pub struct KeyBinding {
    pub scope: BindingScope,
    pub keys: Vec<KeyEvent>,
    /// `None` represents an explicit unbind tombstone that shadows inherited bindings.
    pub command: Option<CommandId>,
    pub args: String,
    pub label: String,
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
    pub label: String,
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
    args: &str,
    label: &str,
    accepts_count: bool,
) -> KeyBinding {
    KeyBinding {
        scope,
        keys: keys.into_iter().map(|k| k.canonical()).collect(),
        command: Some(command),
        args: args.to_string(),
        label: label.to_string(),
        accepts_count,
    }
}

impl Keymap {
    pub fn defaults() -> Self {
        use BindingScope::{
            Browser, Caret, Insert, Normal, NormalWithSelection, Pointer, ReaderHtml, ReaderText,
        };
        let c = KeyEvent::char;
        let ctrl = KeyEvent::ctrl;
        let plain = KeyEvent::plain;
        let shift_enter = KeyEvent {
            code: KeyCode::Enter,
            mods: Modifiers {
                shift: true,
                ..Default::default()
            },
        };
        let ctrl_enter = KeyEvent {
            code: KeyCode::Enter,
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        };
        let alt_enter = KeyEvent {
            code: KeyCode::Enter,
            mods: Modifiers {
                alt: true,
                ..Default::default()
            },
        };

        let bindings = vec![
            // Context-specific Normal overrides
            bind(
                NormalWithSelection,
                vec![c('y')],
                CommandId::YankSelection,
                "",
                "",
                false,
            ),
            bind(
                ReaderHtml,
                vec![plain(KeyCode::Esc)],
                CommandId::ExitReaderOverlay,
                "",
                "",
                false,
            ),
            bind(
                ReaderHtml,
                vec![plain(KeyCode::Tab)],
                CommandId::Reader,
                "text",
                "text",
                false,
            ),
            // Normal: Ctrl bindings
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
            // Normal: multi-key sequences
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
            // Normal: single-key bindings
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
            // Native TUI text reader bindings
            bind(
                ReaderText,
                vec![plain(KeyCode::Esc)],
                CommandId::ExitMode,
                "",
                "",
                false,
            ),
            bind(
                ReaderText,
                vec![c(':')],
                CommandId::OpenCommandPicker,
                "",
                "",
                false,
            ),
            bind(ReaderText, vec![c('q')], CommandId::ExitMode, "", "", false),
            bind(
                ReaderText,
                vec![c('j')],
                CommandId::Scroll,
                "down",
                "",
                true,
            ),
            bind(
                ReaderText,
                vec![plain(KeyCode::Down)],
                CommandId::Scroll,
                "down",
                "",
                true,
            ),
            bind(ReaderText, vec![c('k')], CommandId::Scroll, "up", "", true),
            bind(
                ReaderText,
                vec![plain(KeyCode::Up)],
                CommandId::Scroll,
                "up",
                "",
                true,
            ),
            bind(
                ReaderText,
                vec![c('d')],
                CommandId::ScrollHalfPage,
                "down",
                "down",
                false,
            ),
            bind(
                ReaderText,
                vec![ctrl('d')],
                CommandId::ScrollHalfPage,
                "down",
                "down",
                false,
            ),
            bind(
                ReaderText,
                vec![plain(KeyCode::PageDown)],
                CommandId::ScrollHalfPage,
                "down",
                "down",
                false,
            ),
            bind(
                ReaderText,
                vec![c('u')],
                CommandId::ScrollHalfPage,
                "up",
                "up",
                false,
            ),
            bind(
                ReaderText,
                vec![ctrl('u')],
                CommandId::ScrollHalfPage,
                "up",
                "up",
                false,
            ),
            bind(
                ReaderText,
                vec![plain(KeyCode::PageUp)],
                CommandId::ScrollHalfPage,
                "up",
                "up",
                false,
            ),
            bind(
                ReaderText,
                vec![c('g')],
                CommandId::ScrollTop,
                "",
                "",
                false,
            ),
            bind(
                ReaderText,
                vec![plain(KeyCode::Home)],
                CommandId::ScrollTop,
                "",
                "",
                false,
            ),
            bind(
                ReaderText,
                vec![c('G')],
                CommandId::ScrollBottom,
                "",
                "",
                false,
            ),
            bind(
                ReaderText,
                vec![plain(KeyCode::End)],
                CommandId::ScrollBottom,
                "",
                "",
                false,
            ),
            bind(ReaderText, vec![c('f')], CommandId::LinkJump, "", "", false),
            bind(
                ReaderText,
                vec![c('F')],
                CommandId::LinkJump,
                "new-tab",
                "new tab",
                false,
            ),
            bind(
                ReaderText,
                vec![c('c')],
                CommandId::JumpToCaret,
                "",
                "",
                false,
            ),
            bind(
                ReaderText,
                vec![c('C')],
                CommandId::EnterCaret,
                "",
                "",
                false,
            ),
            bind(
                ReaderText,
                vec![c('v')],
                CommandId::JumpToVisual,
                "",
                "",
                false,
            ),
            bind(
                ReaderText,
                vec![c('V')],
                CommandId::JumpToVisualLine,
                "",
                "",
                false,
            ),
            bind(
                ReaderText,
                vec![c('T')],
                CommandId::TabPicker,
                "",
                "",
                false,
            ),
            bind(ReaderText, vec![c('/')], CommandId::Find, "", "", false),
            bind(ReaderText, vec![c('n')], CommandId::FindNext, "", "", false),
            bind(ReaderText, vec![c('N')], CommandId::FindPrev, "", "", false),
            bind(ReaderText, vec![c('y')], CommandId::Yank, "", "", false),
            bind(
                ReaderText,
                vec![plain(KeyCode::Tab)],
                CommandId::Reader,
                "html",
                "html",
                false,
            ),
            bind(
                ReaderText,
                vec![ctrl('g')],
                CommandId::OpenExternalEditor,
                "",
                "",
                false,
            ),
            // Pointer mode bindings
            bind(
                Pointer,
                vec![plain(KeyCode::Esc)],
                CommandId::ExitMode,
                "",
                "",
                false,
            ),
            bind(
                Pointer,
                vec![c(':')],
                CommandId::OpenCommandPicker,
                "",
                "",
                false,
            ),
            bind(Pointer, vec![c('f')], CommandId::ModeJump, "", "", false),
            bind(
                Pointer,
                vec![c('h')],
                CommandId::PointerMove,
                "left",
                "",
                true,
            ),
            bind(
                Pointer,
                vec![c('l')],
                CommandId::PointerMove,
                "right",
                "",
                true,
            ),
            bind(
                Pointer,
                vec![c('k')],
                CommandId::PointerMove,
                "up",
                "",
                true,
            ),
            bind(
                Pointer,
                vec![c('j')],
                CommandId::PointerMove,
                "down",
                "",
                true,
            ),
            bind(
                Pointer,
                vec![c('H')],
                CommandId::PointerMoveCoarse,
                "left",
                "",
                true,
            ),
            bind(
                Pointer,
                vec![c('L')],
                CommandId::PointerMoveCoarse,
                "right",
                "",
                true,
            ),
            bind(
                Pointer,
                vec![c('K')],
                CommandId::PointerMoveCoarse,
                "up",
                "",
                true,
            ),
            bind(
                Pointer,
                vec![c('J')],
                CommandId::PointerMoveCoarse,
                "down",
                "",
                true,
            ),
            bind(
                Pointer,
                vec![ctrl('h')],
                CommandId::PointerMoveFine,
                "left",
                "",
                true,
            ),
            bind(
                Pointer,
                vec![ctrl('l')],
                CommandId::PointerMoveFine,
                "right",
                "",
                true,
            ),
            bind(
                Pointer,
                vec![ctrl('k')],
                CommandId::PointerMoveFine,
                "up",
                "",
                true,
            ),
            bind(
                Pointer,
                vec![ctrl('j')],
                CommandId::PointerMoveFine,
                "down",
                "",
                true,
            ),
            bind(
                Pointer,
                vec![plain(KeyCode::Enter)],
                CommandId::PointerClick,
                "",
                "",
                false,
            ),
            bind(
                Pointer,
                vec![shift_enter.clone()],
                CommandId::PointerClick,
                "new-tab",
                "new tab",
                false,
            ),
            bind(
                Pointer,
                vec![ctrl_enter.clone()],
                CommandId::PointerClick,
                "new-tab",
                "new tab",
                false,
            ),
            bind(
                Pointer,
                vec![alt_enter.clone()],
                CommandId::PointerClick,
                "new-tab",
                "new tab",
                false,
            ),
            bind(
                Pointer,
                vec![c(' ')],
                CommandId::PointerClick,
                "",
                "",
                false,
            ),
            bind(
                Pointer,
                vec![c('R')],
                CommandId::PointerClick,
                "right",
                "right",
                false,
            ),
            bind(
                Pointer,
                vec![c('c')],
                CommandId::SwitchToCaret,
                "",
                "",
                false,
            ),
            bind(Pointer, vec![c('i')], CommandId::InsertClick, "", "", false),
            bind(
                Pointer,
                vec![c('v')],
                CommandId::ToggleVisual,
                "",
                "",
                false,
            ),
            bind(
                Pointer,
                vec![c('V')],
                CommandId::ToggleVisualLine,
                "",
                "",
                false,
            ),
            bind(Pointer, vec![c('y')], CommandId::Yank, "", "", false),
            bind(Pointer, vec![c('e')], CommandId::PointerSnap, "", "", false),
            bind(
                Pointer,
                vec![plain(KeyCode::Tab)],
                CommandId::PointerSnap,
                "",
                "",
                false,
            ),
            // Caret mode bindings (shared by web Caret and text reader Caret)
            bind(
                Caret,
                vec![plain(KeyCode::Esc)],
                CommandId::ExitMode,
                "",
                "",
                false,
            ),
            bind(
                Caret,
                vec![c(':')],
                CommandId::OpenCommandPicker,
                "",
                "",
                false,
            ),
            bind(Caret, vec![c('f')], CommandId::ModeJump, "", "", false),
            bind(
                Caret,
                vec![c('m')],
                CommandId::SwitchToPointer,
                "",
                "",
                false,
            ),
            bind(Caret, vec![c('v')], CommandId::ToggleVisual, "", "", false),
            bind(
                Caret,
                vec![c('V')],
                CommandId::ToggleVisualLine,
                "",
                "",
                false,
            ),
            bind(
                Caret,
                vec![plain(KeyCode::Enter)],
                CommandId::CaretActivate,
                "",
                "",
                false,
            ),
            bind(
                Caret,
                vec![shift_enter],
                CommandId::CaretActivate,
                "new-tab",
                "new tab",
                false,
            ),
            bind(
                Caret,
                vec![ctrl_enter],
                CommandId::CaretActivate,
                "new-tab",
                "new tab",
                false,
            ),
            bind(
                Caret,
                vec![alt_enter],
                CommandId::CaretActivate,
                "new-tab",
                "new tab",
                false,
            ),
            bind(Caret, vec![c(' ')], CommandId::CaretActivate, "", "", false),
            bind(
                Caret,
                vec![c('R')],
                CommandId::CaretRightClick,
                "",
                "",
                false,
            ),
            bind(Caret, vec![c('i')], CommandId::InsertClick, "", "", false),
            bind(Caret, vec![c('y')], CommandId::Yank, "", "", false),
            bind(
                Caret,
                vec![c('h')],
                CommandId::CaretMove,
                "char-left",
                "",
                true,
            ),
            bind(
                Caret,
                vec![plain(KeyCode::Left)],
                CommandId::CaretMove,
                "char-left",
                "",
                true,
            ),
            bind(
                Caret,
                vec![c('l')],
                CommandId::CaretMove,
                "char-right",
                "",
                true,
            ),
            bind(
                Caret,
                vec![plain(KeyCode::Right)],
                CommandId::CaretMove,
                "char-right",
                "",
                true,
            ),
            bind(
                Caret,
                vec![c('j')],
                CommandId::CaretMove,
                "line-down",
                "",
                true,
            ),
            bind(
                Caret,
                vec![plain(KeyCode::Down)],
                CommandId::CaretMove,
                "line-down",
                "",
                true,
            ),
            bind(
                Caret,
                vec![c('k')],
                CommandId::CaretMove,
                "line-up",
                "",
                true,
            ),
            bind(
                Caret,
                vec![plain(KeyCode::Up)],
                CommandId::CaretMove,
                "line-up",
                "",
                true,
            ),
            bind(
                Caret,
                vec![c('w')],
                CommandId::CaretMove,
                "word-forward",
                "",
                true,
            ),
            bind(
                Caret,
                vec![c('b')],
                CommandId::CaretMove,
                "word-backward",
                "",
                true,
            ),
            bind(
                Caret,
                vec![c('^')],
                CommandId::CaretMove,
                "line-start",
                "",
                false,
            ),
            bind(
                Caret,
                vec![c('0')],
                CommandId::CaretMove,
                "line-start",
                "",
                false,
            ),
            bind(
                Caret,
                vec![plain(KeyCode::Home)],
                CommandId::CaretMove,
                "line-start",
                "",
                false,
            ),
            bind(
                Caret,
                vec![c('$')],
                CommandId::CaretMove,
                "line-end",
                "",
                false,
            ),
            bind(
                Caret,
                vec![plain(KeyCode::End)],
                CommandId::CaretMove,
                "line-end",
                "",
                false,
            ),
            bind(
                Caret,
                vec![c('{')],
                CommandId::CaretMove,
                "para-prev",
                "",
                true,
            ),
            bind(
                Caret,
                vec![c('}')],
                CommandId::CaretMove,
                "para-next",
                "",
                true,
            ),
            // Insert mode bindings
            bind(
                Insert,
                vec![plain(KeyCode::Esc)],
                CommandId::ExitMode,
                "",
                "",
                false,
            ),
            bind(
                Insert,
                vec![ctrl('g')],
                CommandId::OpenExternalEditor,
                "",
                "",
                false,
            ),
            // Browser passthrough mode bindings
            bind(
                Browser,
                vec![plain(KeyCode::Esc)],
                CommandId::ExitMode,
                "",
                "",
                false,
            ),
            bind(Browser, vec![ctrl(']')], CommandId::ExitMode, "", "", false),
        ];

        Self {
            bindings,
            count: None,
            pending: Vec::new(),
        }
    }

    pub fn from_config(cfg: &KeysConfig) -> Result<Self, String> {
        let mut km = if cfg.inherit_defaults {
            Self::defaults()
        } else {
            Self {
                bindings: Vec::new(),
                count: None,
                pending: Vec::new(),
            }
        };
        let tables: &[(BindingScope, &BTreeMap<String, KeyBindingValue>)] = &[
            (BindingScope::Normal, &cfg.normal),
            (BindingScope::NormalWithSelection, &cfg.normal_selection),
            (BindingScope::ReaderHtml, &cfg.reader_html),
            (BindingScope::ReaderText, &cfg.reader_text),
            (BindingScope::Pointer, &cfg.pointer),
            (BindingScope::Caret, &cfg.caret),
            (BindingScope::ReaderCaret, &cfg.reader_caret),
            (BindingScope::Insert, &cfg.insert),
            (BindingScope::Browser, &cfg.browser),
        ];
        for &(scope, map) in tables {
            km.apply_scope_overrides(scope, map)?;
        }
        Ok(km)
    }

    fn apply_scope_overrides(
        &mut self,
        scope: BindingScope,
        map: &BTreeMap<String, KeyBindingValue>,
    ) -> Result<(), String> {
        for (raw_key, value) in map {
            let keys = parse_key_sequence(raw_key).map_err(|e| {
                format!(
                    "invalid key {raw_key:?} in [keys.{}]: {e}",
                    scope.config_name()
                )
            })?;
            if !scope.allows_sequences() && keys.len() != 1 {
                return Err(format!(
                    "multi-key sequences are not allowed in [keys.{}]: {raw_key:?}",
                    scope.config_name()
                ));
            }
            self.bindings
                .retain(|b| !(b.scope == scope && b.keys == keys));
            match value {
                KeyBindingValue::Unbind => {
                    if scope.specificity() > 0 {
                        self.bindings.push(KeyBinding {
                            scope,
                            keys,
                            command: None,
                            args: String::new(),
                            label: String::new(),
                            accepts_count: false,
                        });
                    }
                }
                KeyBindingValue::Command(raw_cmd) => {
                    let (command, args, label) = parse_command_for_scope(scope, raw_cmd)?;
                    let spec = crate::input::commands::command_spec(command);
                    self.bindings.push(KeyBinding {
                        scope,
                        keys,
                        command: Some(command),
                        args,
                        label: label.to_string(),
                        accepts_count: spec.accepts_count,
                    });
                }
            }
        }
        Ok(())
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
        let mut out = Vec::new();
        for b in &self.bindings {
            if b.command != Some(cmd) || !b.scope.matches(ctx) {
                continue;
            }
            let shadowed = self.bindings.iter().any(|other| {
                other.scope.matches(ctx)
                    && other.keys == b.keys
                    && other.scope.specificity() > b.scope.specificity()
            });
            if !shadowed {
                out.push(ShortcutInfo {
                    keys: format_key_sequence(&b.keys),
                    label: b.label.clone(),
                });
            }
        }
        out
    }

    pub fn bindings_for_scope(&self, cmd: CommandId, scope: BindingScope) -> Vec<ShortcutInfo> {
        self.bindings
            .iter()
            .filter(|b| b.scope == scope && b.command == Some(cmd))
            .map(|b| ShortcutInfo {
                keys: format_key_sequence(&b.keys),
                label: b.label.clone(),
            })
            .collect()
    }

    pub fn all_bindings_by_scope(&self, cmd: CommandId) -> Vec<(BindingScope, Vec<ShortcutInfo>)> {
        let mut out = Vec::new();
        for &scope in BindingScope::ALL {
            let list = self.bindings_for_scope(cmd, scope);
            if !list.is_empty() {
                out.push((scope, list));
            }
        }
        out
    }

    pub fn primary_key(&self, scope: BindingScope, cmd: CommandId, args: &str) -> Option<String> {
        self.bindings
            .iter()
            .find(|b| b.scope == scope && b.command == Some(cmd) && b.args == args)
            .map(|b| format_key_sequence(&b.keys))
    }

    fn try_accumulate_count(&mut self, key: &KeyEvent, ctx: &AppContext) -> bool {
        if !ctx.supports_counts() || !self.pending.is_empty() {
            return false;
        }
        if key.mods.ctrl || key.mods.alt || key.mods.super_key {
            return false;
        }
        let KeyCode::Char(ch) = key.code else {
            return false;
        };
        if !ch.is_ascii_digit() || (ch == '0' && self.count.is_none()) {
            return false;
        }
        let digit = (ch as u8 - b'0') as u32;
        let next = self
            .count
            .unwrap_or(0)
            .saturating_mul(10)
            .saturating_add(digit)
            .min(ctx.max_count());
        self.count = Some(next);
        true
    }

    pub fn handle_key(&mut self, key: &KeyEvent, ctx: &AppContext) -> Option<ResolvedCommand> {
        let key = key.canonical();
        if key.code == KeyCode::Esc && !self.pending.is_empty() {
            self.clear();
            return None;
        }
        if self.try_accumulate_count(&key, ctx) {
            return None;
        }

        let mut seq = self.pending.clone();
        seq.push(key);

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
            } else if b.command.is_some() {
                has_longer_prefix = true;
            }
        }

        // Higher-specificity exact match (or tombstone) wins over longer base prefixes.
        if let Some(b) = best_exact {
            if b.scope.specificity() > 0 || !has_longer_prefix {
                let command = b.command?;
                let count = if b.accepts_count {
                    self.count.take().unwrap_or(1)
                } else {
                    self.count = None;
                    1
                };
                self.pending.clear();
                return Some(ResolvedCommand {
                    command,
                    args: b.args.clone(),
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
    use crate::input::commands::{OverlayKind, ReaderSubMode};
    use crate::input::mode::Mode;

    fn ch(c: char) -> KeyEvent {
        KeyEvent::char(c)
    }

    #[test]
    fn keymap_handles_pointer_caret_visual_reader_insert_and_browser_modes() {
        let mut km = Keymap::default();

        // Pointer mode supports counts and Visual/V-Line toggles.
        let ptr_ctx = AppContext {
            mode: Mode::Pointer,
            ..AppContext::default()
        };
        assert_eq!(km.handle_key(&ch('3'), &ptr_ctx), None);
        assert_eq!(
            km.handle_key(&ch('h'), &ptr_ctx),
            Some(ResolvedCommand {
                command: CommandId::PointerMove,
                args: "left".into(),
                count: 3,
            })
        );
        assert_eq!(
            km.handle_key(&ch('v'), &ptr_ctx),
            Some(ResolvedCommand {
                command: CommandId::ToggleVisual,
                args: String::new(),
                count: 1,
            })
        );
        assert_eq!(
            km.handle_key(&ch('V'), &ptr_ctx),
            Some(ResolvedCommand {
                command: CommandId::ToggleVisualLine,
                args: String::new(),
                count: 1,
            })
        );

        // Caret mode supports counts, V/V-Line, m -> to-pointer, Shift-Enter -> new-tab.
        let caret_ctx = AppContext {
            mode: Mode::Caret,
            ..AppContext::default()
        };
        assert_eq!(km.handle_key(&ch('1'), &caret_ctx), None);
        assert_eq!(km.handle_key(&ch('2'), &caret_ctx), None);
        assert_eq!(
            km.handle_key(&ch('w'), &caret_ctx),
            Some(ResolvedCommand {
                command: CommandId::CaretMove,
                args: "word-forward".into(),
                count: 12,
            })
        );
        assert_eq!(
            km.handle_key(&ch('m'), &caret_ctx),
            Some(ResolvedCommand {
                command: CommandId::SwitchToPointer,
                args: String::new(),
                count: 1,
            })
        );
        assert_eq!(
            km.handle_key(
                &KeyEvent {
                    code: KeyCode::Enter,
                    mods: Modifiers {
                        shift: true,
                        ..Default::default()
                    },
                },
                &caret_ctx
            ),
            Some(ResolvedCommand {
                command: CommandId::CaretActivate,
                args: "new-tab".into(),
                count: 1,
            })
        );

        // Text reader supports counts and T -> tabs.
        let rtext_ctx = AppContext {
            overlay: OverlayKind::Reader,
            reader_mode: Some(ReaderSubMode::Normal),
            ..AppContext::default()
        };
        assert_eq!(km.handle_key(&ch('4'), &rtext_ctx), None);
        assert_eq!(
            km.handle_key(&ch('j'), &rtext_ctx),
            Some(ResolvedCommand {
                command: CommandId::Scroll,
                args: "down".into(),
                count: 4,
            })
        );
        assert_eq!(
            km.handle_key(&ch('T'), &rtext_ctx),
            Some(ResolvedCommand {
                command: CommandId::TabPicker,
                args: String::new(),
                count: 1,
            })
        );

        // Insert & Browser do not accumulate counts.
        let ins_ctx = AppContext {
            mode: Mode::Insert,
            ..AppContext::default()
        };
        assert_eq!(km.handle_key(&ch('5'), &ins_ctx), None);
        assert_eq!(km.pending_display(), "");
        assert_eq!(
            km.handle_key(&KeyEvent::ctrl('g'), &ins_ctx),
            Some(ResolvedCommand {
                command: CommandId::OpenExternalEditor,
                args: String::new(),
                count: 1,
            })
        );
    }

    #[test]
    fn keymap_applies_overrides_and_shadowing_unbinds() {
        let mut cfg = KeysConfig::default();
        cfg.normal.insert("u".into(), KeyBindingValue::Unbind);
        cfg.normal_selection
            .insert("y".into(), KeyBindingValue::Unbind);
        cfg.pointer
            .insert("z".into(), KeyBindingValue::Command("snap".into()));

        let mut km = Keymap::from_config(&cfg).unwrap();
        let ctx = AppContext::default();
        assert_eq!(km.handle_key(&ch('u'), &ctx), None);

        let sel_ctx = AppContext {
            has_selection: true,
            ..ctx
        };
        assert_eq!(km.handle_key(&ch('y'), &sel_ctx), None);
        assert_eq!(km.pending_display(), "");

        let ptr_ctx = AppContext {
            mode: Mode::Pointer,
            ..ctx
        };
        assert_eq!(
            km.handle_key(&ch('z'), &ptr_ctx),
            Some(ResolvedCommand {
                command: CommandId::PointerSnap,
                args: String::new(),
                count: 1,
            })
        );
    }

    #[test]
    fn command_palette_bound_outside_insert_and_browser() {
        let mut km = Keymap::defaults();
        let expected = Some(ResolvedCommand {
            command: CommandId::OpenCommandPicker,
            args: String::new(),
            count: 1,
        });

        let contexts = [
            AppContext::default(),
            AppContext {
                reader_overlay_active: true,
                ..AppContext::default()
            },
            AppContext {
                overlay: OverlayKind::Reader,
                reader_mode: Some(ReaderSubMode::Normal),
                ..AppContext::default()
            },
            AppContext {
                mode: Mode::Pointer,
                ..AppContext::default()
            },
            AppContext {
                mode: Mode::Caret,
                ..AppContext::default()
            },
            AppContext {
                overlay: OverlayKind::Reader,
                reader_mode: Some(ReaderSubMode::Caret),
                ..AppContext::default()
            },
        ];
        for ctx in contexts {
            assert_eq!(km.handle_key(&ch(':'), &ctx), expected);
            km.clear();
        }

        for mode in [Mode::Insert, Mode::Browser] {
            let ctx = AppContext {
                mode,
                ..AppContext::default()
            };
            assert_eq!(km.handle_key(&ch(':'), &ctx), None);
            km.clear();
        }
    }
}
