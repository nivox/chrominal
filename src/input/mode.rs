use crate::ui::context_menu::ContextMenuState;
use crate::ui::dialog::DialogState;
use crate::ui::picker::PickerState;
use crate::ui::prompt::PromptState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Mode {
    Normal,
    Insert,
    Browser,
    Visual,
    Caret,
    Hints,
}

pub enum Overlay {
    None,
    Prompt(PromptState),
    Picker(PickerState<String>),
    Dialog(DialogState),
    ContextMenu(ContextMenuState),
    Help,
}
