use crate::input::commands::CommandId;
use crate::ui::context_menu::ContextMenuState;
use crate::ui::dialog::DialogState;
use crate::ui::picker::PickerState;
use crate::ui::prompt::PromptState;
use crate::ui::reader::ReaderState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Mode {
    Normal,
    Insert,
    Browser,
    Visual,
    Caret,
    Hints,
    Jump,
}

#[derive(Debug, Clone)]
pub enum PickerPayload {
    Tab(String),
    Link {
        idx: usize,
        href: String,
    },
    Outline {
        idx: usize,
    },
    Bookmark {
        url: String,
        new_tab: bool,
    },
    Cookie {
        name: String,
        domain: String,
        path: String,
    },
    SearchMatch {
        node_idx: usize,
        utf16_start: usize,
        utf16_len: usize,
    },
    ReaderSearchMatch {
        line_idx: usize,
    },
    Command(CommandId),
}

#[allow(clippy::large_enum_variant)]
pub enum Overlay {
    None,
    Prompt(PromptState),
    Picker(PickerState<PickerPayload>),
    Dialog(DialogState),
    ContextMenu(ContextMenuState),
    Reader(ReaderState),
    Help,
}
