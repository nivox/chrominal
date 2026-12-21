use crate::term::input::{KeyCode, KeyEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaretDir {
    Forward,
    Backward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaretUnit {
    Character,
    Word,
    Line,
    LineBoundary,
    ParagraphBoundary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaretCommand {
    None,
    Exit,
    ToggleVisual,
    ToggleVisualLine,
    StartJump,
    SwitchToPointer,
    Activate {
        new_tab: bool,
    },
    RightClick,
    InsertClick,
    Yank,
    Move {
        dir: CaretDir,
        unit: CaretUnit,
        count: u32,
    },
}

/// Shared Vim-style Caret keymap used by both the HTML view and the native Text Reader.
#[derive(Debug, Default, Clone)]
pub struct CaretKeymap {
    count: Option<u32>,
}

impl CaretKeymap {
    pub fn clear(&mut self) {
        self.count = None;
    }

    pub fn pending_display(&self) -> String {
        self.count.map(|c| c.to_string()).unwrap_or_default()
    }

    pub fn handle_key(&mut self, key: &KeyEvent) -> CaretCommand {
        if let KeyCode::Char(ch) = key.code {
            if !key.mods.ctrl
                && !key.mods.alt
                && ch.is_ascii_digit()
                && (ch != '0' || self.count.is_some())
            {
                let digit = (ch as u8 - b'0') as u32;
                self.count = Some(
                    self.count
                        .unwrap_or(0)
                        .saturating_mul(10)
                        .saturating_add(digit)
                        .min(200),
                );
                return CaretCommand::None;
            }
        }

        let count = self.count.take().unwrap_or(1);

        match (&key.code, key.mods.ctrl) {
            (KeyCode::Esc, _) => CaretCommand::Exit,
            (KeyCode::Char('f'), false) => CaretCommand::StartJump,
            (KeyCode::Char('m'), false) => CaretCommand::SwitchToPointer,
            (KeyCode::Char('v'), false) => CaretCommand::ToggleVisual,
            (KeyCode::Char('V'), false) => CaretCommand::ToggleVisualLine,
            (KeyCode::Enter, _) => CaretCommand::Activate {
                new_tab: key.mods.shift || key.mods.ctrl || key.mods.alt,
            },
            (KeyCode::Char(' '), false) => CaretCommand::Activate { new_tab: false },
            (KeyCode::Char('R'), false) => CaretCommand::RightClick,
            (KeyCode::Char('i'), false) => CaretCommand::InsertClick,
            (KeyCode::Char('y'), false) => CaretCommand::Yank,
            (KeyCode::Char('h'), false) | (KeyCode::Left, false) => CaretCommand::Move {
                dir: CaretDir::Backward,
                unit: CaretUnit::Character,
                count,
            },
            (KeyCode::Char('l'), false) | (KeyCode::Right, false) => CaretCommand::Move {
                dir: CaretDir::Forward,
                unit: CaretUnit::Character,
                count,
            },
            (KeyCode::Char('j'), false) | (KeyCode::Down, false) => CaretCommand::Move {
                dir: CaretDir::Forward,
                unit: CaretUnit::Line,
                count,
            },
            (KeyCode::Char('k'), false) | (KeyCode::Up, false) => CaretCommand::Move {
                dir: CaretDir::Backward,
                unit: CaretUnit::Line,
                count,
            },
            (KeyCode::Char('w'), false) => CaretCommand::Move {
                dir: CaretDir::Forward,
                unit: CaretUnit::Word,
                count,
            },
            (KeyCode::Char('b'), false) => CaretCommand::Move {
                dir: CaretDir::Backward,
                unit: CaretUnit::Word,
                count,
            },
            (KeyCode::Char('^'), false) | (KeyCode::Char('0'), false) | (KeyCode::Home, false) => {
                CaretCommand::Move {
                    dir: CaretDir::Backward,
                    unit: CaretUnit::LineBoundary,
                    count: 1,
                }
            }
            (KeyCode::Char('$'), false) | (KeyCode::End, false) => CaretCommand::Move {
                dir: CaretDir::Forward,
                unit: CaretUnit::LineBoundary,
                count: 1,
            },
            (KeyCode::Char('{'), false) => CaretCommand::Move {
                dir: CaretDir::Backward,
                unit: CaretUnit::ParagraphBoundary,
                count,
            },
            (KeyCode::Char('}'), false) => CaretCommand::Move {
                dir: CaretDir::Forward,
                unit: CaretUnit::ParagraphBoundary,
                count,
            },
            _ => CaretCommand::None,
        }
    }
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
    fn caret_keymap_handles_counts_motions_and_actions() {
        let mut km = CaretKeymap::default();
        assert_eq!(km.handle_key(&ch('1')), CaretCommand::None);
        assert_eq!(km.handle_key(&ch('2')), CaretCommand::None);
        assert_eq!(km.pending_display(), "12");
        assert_eq!(
            km.handle_key(&ch('w')),
            CaretCommand::Move {
                dir: CaretDir::Forward,
                unit: CaretUnit::Word,
                count: 12,
            }
        );
        assert_eq!(km.pending_display(), "");
        assert_eq!(
            km.handle_key(&ch('0')),
            CaretCommand::Move {
                dir: CaretDir::Backward,
                unit: CaretUnit::LineBoundary,
                count: 1,
            }
        );
        assert_eq!(km.handle_key(&ch('v')), CaretCommand::ToggleVisual);
        assert_eq!(km.handle_key(&ch('V')), CaretCommand::ToggleVisualLine);
        assert_eq!(km.handle_key(&ch('m')), CaretCommand::SwitchToPointer);
        assert_eq!(km.handle_key(&ch('f')), CaretCommand::StartJump);
        assert_eq!(km.handle_key(&ch('y')), CaretCommand::Yank);
        assert_eq!(
            km.handle_key(&ch(' ')),
            CaretCommand::Activate { new_tab: false }
        );
        assert_eq!(
            km.handle_key(&KeyEvent {
                code: KeyCode::Enter,
                mods: Modifiers {
                    shift: true,
                    ..Default::default()
                },
            }),
            CaretCommand::Activate { new_tab: true }
        );
        assert_eq!(
            km.handle_key(&KeyEvent {
                code: KeyCode::Esc,
                mods: Modifiers::default(),
            }),
            CaretCommand::Exit
        );
    }
}
