use crate::ui::prompt::PromptState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Mode {
    Normal,
    Insert,
    Browser,
    Visual,
    Hints,
}

#[derive(Debug, Clone)]
pub enum Overlay {
    None,
    Prompt(PromptState),
}
