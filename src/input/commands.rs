use crate::input::mode::Mode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverlayKind {
    #[default]
    None,
    Prompt,
    Picker,
    Dialog,
    ContextMenu,
    Reader,
    Help,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReaderSubMode {
    Normal,
    Caret,
    Jump,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BindingScope {
    Normal,
    NormalWithSelection,
    ReaderHtml,
    ReaderText,
    Pointer,
    Caret,
    ReaderCaret,
    Insert,
    Browser,
}

impl BindingScope {
    pub const ALL: &'static [BindingScope] = &[
        BindingScope::Normal,
        BindingScope::NormalWithSelection,
        BindingScope::ReaderHtml,
        BindingScope::ReaderText,
        BindingScope::Pointer,
        BindingScope::Caret,
        BindingScope::ReaderCaret,
        BindingScope::Insert,
        BindingScope::Browser,
    ];

    pub fn config_name(self) -> &'static str {
        match self {
            BindingScope::Normal => "normal",
            BindingScope::NormalWithSelection => "normal_selection",
            BindingScope::ReaderHtml => "reader_html",
            BindingScope::ReaderText => "reader_text",
            BindingScope::Pointer => "pointer",
            BindingScope::Caret => "caret",
            BindingScope::ReaderCaret => "reader_caret",
            BindingScope::Insert => "insert",
            BindingScope::Browser => "browser",
        }
    }

    pub fn matches(self, ctx: &AppContext) -> bool {
        if ctx.overlay == OverlayKind::Reader {
            return match self {
                BindingScope::ReaderText => ctx.reader_mode == Some(ReaderSubMode::Normal),
                BindingScope::Caret | BindingScope::ReaderCaret => {
                    ctx.reader_mode == Some(ReaderSubMode::Caret)
                }
                _ => false,
            };
        }
        if ctx.overlay != OverlayKind::None {
            return false;
        }
        match self {
            BindingScope::Normal => ctx.mode == Mode::Normal,
            BindingScope::NormalWithSelection => ctx.mode == Mode::Normal && ctx.has_selection,
            BindingScope::ReaderHtml => ctx.mode == Mode::Normal && ctx.reader_overlay_active,
            BindingScope::ReaderText | BindingScope::ReaderCaret => false,
            BindingScope::Pointer => ctx.mode == Mode::Pointer,
            BindingScope::Caret => ctx.mode == Mode::Caret,
            BindingScope::Insert => ctx.mode == Mode::Insert,
            BindingScope::Browser => ctx.mode == Mode::Browser,
        }
    }

    pub fn specificity(self) -> u8 {
        match self {
            BindingScope::NormalWithSelection
            | BindingScope::ReaderHtml
            | BindingScope::ReaderCaret => 1,
            _ => 0,
        }
    }

    pub fn allows_sequences(self) -> bool {
        !matches!(self, BindingScope::Insert | BindingScope::Browser)
    }

    pub fn accepts_command_scopes(self, cmd_scopes: &[BindingScope]) -> bool {
        if cmd_scopes.contains(&self) {
            return true;
        }
        match self {
            BindingScope::NormalWithSelection | BindingScope::ReaderHtml => {
                cmd_scopes.contains(&BindingScope::Normal)
            }
            BindingScope::ReaderCaret => cmd_scopes.contains(&BindingScope::Caret),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppContext {
    pub mode: Mode,
    pub overlay: OverlayKind,
    pub reader_mode: Option<ReaderSubMode>,
    pub has_active_tab: bool,
    pub multiple_tabs: bool,
    pub has_selection: bool,
    pub reader_overlay_active: bool,
    pub has_last_search: bool,
}

impl Default for AppContext {
    fn default() -> Self {
        Self {
            mode: Mode::Normal,
            overlay: OverlayKind::None,
            reader_mode: None,
            has_active_tab: true,
            multiple_tabs: false,
            has_selection: false,
            reader_overlay_active: false,
            has_last_search: false,
        }
    }
}

impl AppContext {
    pub fn supports_counts(&self) -> bool {
        if self.overlay == OverlayKind::Reader {
            return matches!(
                self.reader_mode,
                Some(ReaderSubMode::Normal | ReaderSubMode::Caret)
            );
        }
        self.overlay == OverlayKind::None && !matches!(self.mode, Mode::Insert | Mode::Browser)
    }

    pub fn max_count(&self) -> u32 {
        if self.overlay == OverlayKind::Reader {
            return if self.reader_mode == Some(ReaderSubMode::Caret) {
                200
            } else {
                999
            };
        }
        if self.mode == Mode::Caret {
            200
        } else {
            999
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommandId {
    OpenCommandPicker,
    Quit,
    Open,
    TabNew,
    TabClose,
    TabNext,
    TabPrev,
    TabLast,
    TabPicker,
    Reload,
    HistoryBack,
    HistoryForward,
    Scroll,
    ScrollHalfPage,
    ScrollTop,
    ScrollBottom,
    Find,
    FindBackward,
    FindNext,
    FindPrev,
    YankUrl,
    YankSelection,
    OpenClipboard,
    EnterInsert,
    EnterBrowser,
    EnterPointer,
    JumpToPointer,
    EnterCaret,
    JumpToCaret,
    JumpToVisual,
    JumpToVisualLine,
    LinkJump,
    Hints,
    FocusInput,
    LinkPicker,
    OutlinePicker,
    JumpHeadingNext,
    JumpHeadingPrev,
    Reader,
    ExitReaderOverlay,
    Bookmark,
    Cookies,
    ToggleTopBar,
    TogglePerfBar,
    DarkMode,
    OpenChrome,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Help,
    Shortcuts,
    // Mode & reader actions
    ExitMode,
    OpenExternalEditor,
    PointerMove,
    PointerMoveCoarse,
    PointerMoveFine,
    PointerClick,
    PointerSnap,
    CaretMove,
    CaretActivate,
    CaretRightClick,
    InsertClick,
    ToggleVisual,
    ToggleVisualLine,
    ModeJump,
    SwitchToPointer,
    SwitchToCaret,
    Yank,
}

pub struct ArgChoice {
    pub value: &'static str,
    pub aliases: &'static [&'static str],
    pub description: &'static str,
}

pub struct ArgSpec {
    pub name: &'static str,
    pub required: bool,
    pub description: &'static str,
    pub choices: &'static [ArgChoice],
}

pub struct CommandSpec {
    pub id: CommandId,
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub summary: &'static str,
    pub description: &'static str,
    pub args: &'static [ArgSpec],
    pub scopes: &'static [BindingScope],
    pub accepts_count: bool,
    pub available: fn(&AppContext) -> bool,
    pub show_in_picker: bool,
}

fn always(_ctx: &AppContext) -> bool {
    true
}

fn has_multiple_tabs(ctx: &AppContext) -> bool {
    ctx.multiple_tabs
}

fn has_selection(ctx: &AppContext) -> bool {
    ctx.has_selection
}

fn has_last_search(ctx: &AppContext) -> bool {
    ctx.has_last_search
}

fn in_reader_overlay(ctx: &AppContext) -> bool {
    ctx.reader_overlay_active
}

const SCOPE_NORMAL: &[BindingScope] = &[BindingScope::Normal];
const SCOPE_COMMAND_PALETTE: &[BindingScope] = &[
    BindingScope::Normal,
    BindingScope::ReaderText,
    BindingScope::Pointer,
    BindingScope::Caret,
];
const SCOPE_NORMAL_SEL: &[BindingScope] = &[BindingScope::NormalWithSelection];
const SCOPE_READER_HTML: &[BindingScope] = &[BindingScope::ReaderHtml];
const SCOPE_NORMAL_AND_READER_TEXT: &[BindingScope] =
    &[BindingScope::Normal, BindingScope::ReaderText];
const SCOPE_NORMAL_AND_READERS: &[BindingScope] = &[
    BindingScope::Normal,
    BindingScope::ReaderHtml,
    BindingScope::ReaderText,
];
const SCOPE_POINTER: &[BindingScope] = &[BindingScope::Pointer];
const SCOPE_CARET: &[BindingScope] = &[BindingScope::Caret];
const SCOPE_CARET_BOTH: &[BindingScope] = &[BindingScope::Caret, BindingScope::ReaderCaret];
const SCOPE_POINTER_AND_CARET: &[BindingScope] = &[BindingScope::Pointer, BindingScope::Caret];
const SCOPE_POINTER_AND_CARETS: &[BindingScope] = &[
    BindingScope::Pointer,
    BindingScope::Caret,
    BindingScope::ReaderCaret,
];
const SCOPE_YANK_MODES: &[BindingScope] = &[
    BindingScope::Pointer,
    BindingScope::Caret,
    BindingScope::ReaderCaret,
    BindingScope::ReaderText,
];
const SCOPE_EDITOR_MODES: &[BindingScope] = &[BindingScope::Insert, BindingScope::ReaderText];
const SCOPE_EXIT_MODES: &[BindingScope] = &[
    BindingScope::Pointer,
    BindingScope::Caret,
    BindingScope::ReaderCaret,
    BindingScope::Insert,
    BindingScope::Browser,
    BindingScope::ReaderText,
];

const OPEN_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "url",
    required: false,
    description:
        "URL or search query to open in the current tab. Omit to open the bookmark picker.",
    choices: &[],
}];

const TABNEW_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "url",
    required: false,
    description: "URL or search query to open in a new tab. Omit to open a blank tab.",
    choices: &[],
}];

const RELOAD_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "mode",
    required: false,
    description: "Reload behavior.",
    choices: &[ArgChoice {
        value: "hard",
        aliases: &["bypass-cache"],
        description: "Reload ignoring cached resources.",
    }],
}];

const SCROLL_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "direction",
    required: true,
    description: "Direction to scroll.",
    choices: &[
        ArgChoice {
            value: "down",
            aliases: &[],
            description: "Scroll down.",
        },
        ArgChoice {
            value: "up",
            aliases: &[],
            description: "Scroll up.",
        },
        ArgChoice {
            value: "left",
            aliases: &[],
            description: "Scroll left.",
        },
        ArgChoice {
            value: "right",
            aliases: &[],
            description: "Scroll right.",
        },
    ],
}];

const SCROLL_HALF_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "direction",
    required: true,
    description: "Direction to scroll half a page.",
    choices: &[
        ArgChoice {
            value: "down",
            aliases: &[],
            description: "Scroll half a page down.",
        },
        ArgChoice {
            value: "up",
            aliases: &[],
            description: "Scroll half a page up.",
        },
    ],
}];

const TARGET_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "target",
    required: false,
    description: "Where to open the target.",
    choices: &[ArgChoice {
        value: "new-tab",
        aliases: &[],
        description: "Open in a new tab instead of the current tab.",
    }],
}];

const HINTS_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "mode",
    required: false,
    description: "Action to perform when a hint is selected.",
    choices: &[
        ArgChoice {
            value: "new-tab",
            aliases: &[],
            description: "Open the hinted link in a new tab.",
        },
        ArgChoice {
            value: "yank",
            aliases: &[],
            description: "Copy the hinted link URL to the clipboard.",
        },
    ],
}];

const READER_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "mode",
    required: false,
    description: "Reader presentation mode (defaults to `text`).",
    choices: &[
        ArgChoice {
            value: "text",
            aliases: &[],
            description: "Native TUI markdown reader.",
        },
        ArgChoice {
            value: "html",
            aliases: &["overlay"],
            description: "In-page Readability HTML overlay.",
        },
    ],
}];

const DARK_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "mode",
    required: false,
    description: "Dark mode for the active tab (omit to cycle off -> prefer -> force).",
    choices: &[
        ArgChoice {
            value: "off",
            aliases: &[],
            description: "Disable dark mode overrides for this tab.",
        },
        ArgChoice {
            value: "prefer",
            aliases: &[],
            description: "Emulate prefers-color-scheme: dark for native dark themes.",
        },
        ArgChoice {
            value: "force",
            aliases: &[],
            description: "Force Chromium Auto Dark Theme on light pages.",
        },
    ],
}];

const COOKIES_ARGS: &[ArgSpec] = &[
    ArgSpec {
        name: "action",
        required: false,
        description: "Omit to open the cookie picker.",
        choices: &[ArgChoice {
            value: "clear",
            aliases: &[],
            description: "Clear cookies instead of opening the cookie picker.",
        }],
    },
    ArgSpec {
        name: "domain",
        required: false,
        description: "Domain name or `.` for the current host (omit to clear all cookies).",
        choices: &[],
    },
];

const POINTER_DIR_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "direction",
    required: true,
    description: "Direction to move the Pointer cursor.",
    choices: &[
        ArgChoice {
            value: "left",
            aliases: &[],
            description: "Move left.",
        },
        ArgChoice {
            value: "right",
            aliases: &[],
            description: "Move right.",
        },
        ArgChoice {
            value: "up",
            aliases: &[],
            description: "Move up.",
        },
        ArgChoice {
            value: "down",
            aliases: &[],
            description: "Move down.",
        },
    ],
}];

const POINTER_CLICK_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "button",
    required: false,
    description: "Mouse button or action (defaults to `left`).",
    choices: &[
        ArgChoice {
            value: "left",
            aliases: &[],
            description: "Left-click at pointer.",
        },
        ArgChoice {
            value: "new-tab",
            aliases: &["middle"],
            description: "Open link at pointer in a new tab.",
        },
        ArgChoice {
            value: "right",
            aliases: &[],
            description: "Right-click at pointer.",
        },
    ],
}];

const CARET_MOVE_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "motion",
    required: true,
    description: "Caret navigation motion.",
    choices: &[
        ArgChoice {
            value: "char-left",
            aliases: &[],
            description: "Move one character left.",
        },
        ArgChoice {
            value: "char-right",
            aliases: &[],
            description: "Move one character right.",
        },
        ArgChoice {
            value: "line-up",
            aliases: &[],
            description: "Move one line up.",
        },
        ArgChoice {
            value: "line-down",
            aliases: &[],
            description: "Move one line down.",
        },
        ArgChoice {
            value: "word-forward",
            aliases: &[],
            description: "Move forward one word.",
        },
        ArgChoice {
            value: "word-backward",
            aliases: &[],
            description: "Move backward one word.",
        },
        ArgChoice {
            value: "line-start",
            aliases: &[],
            description: "Move to start of line.",
        },
        ArgChoice {
            value: "line-end",
            aliases: &[],
            description: "Move to end of line.",
        },
        ArgChoice {
            value: "para-prev",
            aliases: &[],
            description: "Move to previous paragraph boundary.",
        },
        ArgChoice {
            value: "para-next",
            aliases: &[],
            description: "Move to next paragraph boundary.",
        },
    ],
}];

pub const ALL_COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: CommandId::OpenCommandPicker,
        name: "commands",
        aliases: &[],
        summary: "Open the command picker",
        description: "Open the fuzzy command picker showing commands available in the current context.",
        args: &[],
        scopes: SCOPE_COMMAND_PALETTE,
        accepts_count: false,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::Quit,
        name: "quit",
        aliases: &["q"],
        summary: "Quit chrominal",
        description: "Close chrominal and terminate the session.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::Open,
        name: "open",
        aliases: &["o"],
        summary: "Open a URL or bookmark",
        description: "Navigate the current tab to a URL or search query. When called without arguments, opens the bookmark/URL picker.",
        args: OPEN_ARGS,
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::TabNew,
        name: "tabnew",
        aliases: &["t"],
        summary: "Open a new tab",
        description: "Open a new tab with the given URL or search query, `--picker` for the bookmark picker, or a blank tab if omitted.",
        args: TABNEW_ARGS,
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::TabClose,
        name: "tabclose",
        aliases: &["close"],
        summary: "Close the current tab",
        description: "Close the active tab. Quits chrominal if it was the last tab.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::TabNext,
        name: "tabnext",
        aliases: &[],
        summary: "Switch to the next tab",
        description: "Switch focus to the next tab, wrapping around at the end.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: has_multiple_tabs,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::TabPrev,
        name: "tabprev",
        aliases: &[],
        summary: "Switch to the previous tab",
        description: "Switch focus to the previous tab, wrapping around at the start.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: has_multiple_tabs,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::TabLast,
        name: "tablast",
        aliases: &[],
        summary: "Switch to the last used tab",
        description: "Switch focus back to the most recently used tab.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: has_multiple_tabs,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::TabPicker,
        name: "tabs",
        aliases: &[],
        summary: "Open the tab picker",
        description: "Open the fuzzy tab picker with live thumbnail previews.",
        args: &[],
        scopes: SCOPE_NORMAL_AND_READER_TEXT,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::Reload,
        name: "reload",
        aliases: &["r"],
        summary: "Reload the current page",
        description: "Reload the active tab. Pass `hard` to bypass the browser cache.",
        args: RELOAD_ARGS,
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::HistoryBack,
        name: "back",
        aliases: &[],
        summary: "Navigate back in history",
        description: "Go back one entry in the active tab's navigation history.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::HistoryForward,
        name: "forward",
        aliases: &[],
        summary: "Navigate forward in history",
        description: "Go forward one entry in the active tab's navigation history.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::Scroll,
        name: "scroll",
        aliases: &[],
        summary: "Scroll the page or reader",
        description: "Scroll the active viewport or native text reader by a relative offset.",
        args: SCROLL_ARGS,
        scopes: SCOPE_NORMAL_AND_READER_TEXT,
        accepts_count: true,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::ScrollHalfPage,
        name: "scroll-half",
        aliases: &[],
        summary: "Scroll half a page",
        description: "Scroll the active viewport or native text reader up or down by half a page.",
        args: SCROLL_HALF_ARGS,
        scopes: SCOPE_NORMAL_AND_READER_TEXT,
        accepts_count: false,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::ScrollTop,
        name: "scroll-top",
        aliases: &[],
        summary: "Scroll to the top of the page",
        description: "Jump to the top of the active document or reader view.",
        args: &[],
        scopes: SCOPE_NORMAL_AND_READER_TEXT,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::ScrollBottom,
        name: "scroll-bottom",
        aliases: &[],
        summary: "Scroll to the bottom of the page",
        description: "Jump to the bottom of the active document or reader view.",
        args: &[],
        scopes: SCOPE_NORMAL_AND_READER_TEXT,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::Find,
        name: "find",
        aliases: &[],
        summary: "Search in the current page",
        description: "Open the live in-page or reader search picker.",
        args: &[],
        scopes: SCOPE_NORMAL_AND_READER_TEXT,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::FindBackward,
        name: "find-backward",
        aliases: &[],
        summary: "Search backward in the page",
        description: "Open the backward search prompt.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::FindNext,
        name: "find-next",
        aliases: &[],
        summary: "Jump to next search match",
        description: "Repeat the last search forward.",
        args: &[],
        scopes: SCOPE_NORMAL_AND_READER_TEXT,
        accepts_count: false,
        available: has_last_search,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::FindPrev,
        name: "find-prev",
        aliases: &[],
        summary: "Jump to previous search match",
        description: "Repeat the last search backward.",
        args: &[],
        scopes: SCOPE_NORMAL_AND_READER_TEXT,
        accepts_count: false,
        available: has_last_search,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::YankUrl,
        name: "yank-url",
        aliases: &[],
        summary: "Copy the current URL",
        description: "Copy the active tab's URL to the clipboard via OSC 52.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::YankSelection,
        name: "yank-selection",
        aliases: &[],
        summary: "Copy the current selection",
        description: "Copy the active browser text selection to the clipboard via OSC 52.",
        args: &[],
        scopes: SCOPE_NORMAL_SEL,
        accepts_count: false,
        available: has_selection,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::OpenClipboard,
        name: "open-clipboard",
        aliases: &[],
        summary: "Open URL from clipboard",
        description: "Read the clipboard via OSC 52 and navigate to it.",
        args: TARGET_ARGS,
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::EnterInsert,
        name: "insert",
        aliases: &[],
        summary: "Enter Insert mode",
        description: "Enter Insert mode if an editable input element is focused.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::EnterBrowser,
        name: "browser",
        aliases: &[],
        summary: "Enter Browser mode",
        description: "Forward all keystrokes directly to Chrome until Esc or Ctrl-].",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::EnterPointer,
        name: "pointer",
        aliases: &[],
        summary: "Enter Pointer mode",
        description: "Enter keyboard-driven pixel pointer mode at the mouse position.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::JumpToPointer,
        name: "jump-pointer",
        aliases: &[],
        summary: "Jump and enter Pointer mode",
        description: "Start incremental text jump and enter Pointer mode at the match.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::EnterCaret,
        name: "caret",
        aliases: &[],
        summary: "Enter Caret mode",
        description: "Enter Vim-style caret navigation mode.",
        args: &[],
        scopes: SCOPE_NORMAL_AND_READER_TEXT,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::JumpToCaret,
        name: "jump-caret",
        aliases: &[],
        summary: "Jump and enter Caret mode",
        description: "Start incremental text jump and place the caret at the match.",
        args: &[],
        scopes: SCOPE_NORMAL_AND_READER_TEXT,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::JumpToVisual,
        name: "jump-visual",
        aliases: &[],
        summary: "Jump and enter Visual selection",
        description: "Start incremental text jump and enter character-wise Visual selection at the match.",
        args: &[],
        scopes: SCOPE_NORMAL_AND_READER_TEXT,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::JumpToVisualLine,
        name: "jump-visual-line",
        aliases: &[],
        summary: "Jump and enter Visual Line selection",
        description: "Start incremental text jump and enter line-wise V-Line selection at the match.",
        args: &[],
        scopes: SCOPE_NORMAL_AND_READER_TEXT,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::LinkJump,
        name: "link-jump",
        aliases: &[],
        summary: "Incremental link jump",
        description: "Filter and jump directly to a visible link by typing its text.",
        args: TARGET_ARGS,
        scopes: SCOPE_NORMAL_AND_READER_TEXT,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::Hints,
        name: "hints",
        aliases: &[],
        summary: "Show link hints",
        description: "Overlay hint labels on interactive elements in the viewport.",
        args: HINTS_ARGS,
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::FocusInput,
        name: "focus-input",
        aliases: &[],
        summary: "Focus the first input",
        description: "Focus the first visible editable input field on the page.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::LinkPicker,
        name: "links",
        aliases: &[],
        summary: "Open the link picker",
        description: "List all links on the current page in a fuzzy picker.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::OutlinePicker,
        name: "outline",
        aliases: &[],
        summary: "Open the page outline picker",
        description: "List headings and landmarks on the page to jump to them.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::JumpHeadingNext,
        name: "next-heading",
        aliases: &[],
        summary: "Jump to the next heading",
        description: "Scroll to the next heading element in the document.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::JumpHeadingPrev,
        name: "prev-heading",
        aliases: &[],
        summary: "Jump to the previous heading",
        description: "Scroll to the previous heading element in the document.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::Reader,
        name: "reader",
        aliases: &[],
        summary: "Open article in reader mode",
        description: "Extract the current article using Readability and display it in either the native TUI markdown reader or the in-page HTML overlay.",
        args: READER_ARGS,
        scopes: SCOPE_NORMAL_AND_READERS,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::ExitReaderOverlay,
        name: "reader-exit",
        aliases: &[],
        summary: "Exit reader HTML overlay",
        description: "Dismiss the in-page Readability HTML overlay and return to the original page.",
        args: &[],
        scopes: SCOPE_READER_HTML,
        accepts_count: false,
        available: in_reader_overlay,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::Bookmark,
        name: "bookmark",
        aliases: &["bm"],
        summary: "Toggle bookmark for current page",
        description: "Add or remove the active tab's URL from the profile bookmarks.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::Cookies,
        name: "cookies",
        aliases: &[],
        summary: "Inspect or clear cookies",
        description: "Open the cookie picker to inspect and delete stored cookies, or pass `clear` to remove cookies.",
        args: COOKIES_ARGS,
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::ToggleTopBar,
        name: "topbar",
        aliases: &[],
        summary: "Toggle the top bar",
        description: "Show or hide the top title/URL bar and resize the viewport.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::TogglePerfBar,
        name: "perfbar",
        aliases: &[],
        summary: "Toggle the performance info bar",
        description: "Show or hide a 1-row performance bar above the status bar and resize the viewport.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::DarkMode,
        name: "dark",
        aliases: &["dark-mode"],
        summary: "Set or cycle dark mode for the current tab",
        description: "Control dark mode for the active tab (`off`, `prefer`, or `force`). Omit the argument to cycle through modes.",
        args: DARK_ARGS,
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::OpenChrome,
        name: "chrome",
        aliases: &[],
        summary: "Open profile in Chrome GUI",
        description: "Close chrominal and launch a standard Chrome window using the current profile.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::ZoomIn,
        name: "zoom-in",
        aliases: &[],
        summary: "Zoom in",
        description: "Increase page zoom level by one step.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::ZoomOut,
        name: "zoom-out",
        aliases: &[],
        summary: "Zoom out",
        description: "Decrease page zoom level by one step.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::ZoomReset,
        name: "zoom-reset",
        aliases: &[],
        summary: "Reset zoom to 100%",
        description: "Reset page zoom level back to 100%.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::Help,
        name: "help",
        aliases: &[],
        summary: "Show quick usage guide",
        description: "Open a scrollable quick-start guide covering modes, navigation, selection, reader mode, and commands using your active shortcuts.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::Shortcuts,
        name: "shortcuts",
        aliases: &[],
        summary: "Show all actions and shortcuts",
        description: "Open a searchable list of all actions across every mode and reader, showing their contexts, arguments, and active shortcuts.",
        args: &[],
        scopes: SCOPE_NORMAL,
        accepts_count: false,
        available: always,
        show_in_picker: true,
    },
    // Mode & reader actions
    CommandSpec {
        id: CommandId::ExitMode,
        name: "exit",
        aliases: &["close"],
        summary: "Exit current mode or reader",
        description: "Clear active selection (in Pointer/Caret) or exit the current mode/reader back to the previous mode.",
        args: &[],
        scopes: SCOPE_EXIT_MODES,
        accepts_count: false,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::OpenExternalEditor,
        name: "editor",
        aliases: &[],
        summary: "Open in external editor",
        description: "Open the focused input or reader article in the configured external editor ($VISUAL / $EDITOR).",
        args: &[],
        scopes: SCOPE_EDITOR_MODES,
        accepts_count: false,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::PointerMove,
        name: "move",
        aliases: &[],
        summary: "Move Pointer cursor",
        description: "Move the Pointer cursor by one terminal cell (supports counts).",
        args: POINTER_DIR_ARGS,
        scopes: SCOPE_POINTER,
        accepts_count: true,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::PointerMoveCoarse,
        name: "move-coarse",
        aliases: &[],
        summary: "Move Pointer cursor coarsely",
        description: "Move the Pointer cursor by `navigation.pointer_coarse_cells` cells (supports counts).",
        args: POINTER_DIR_ARGS,
        scopes: SCOPE_POINTER,
        accepts_count: true,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::PointerMoveFine,
        name: "move-fine",
        aliases: &[],
        summary: "Move Pointer cursor finely",
        description: "Move the Pointer cursor by `navigation.pointer_fine_px` CSS pixels (supports counts).",
        args: POINTER_DIR_ARGS,
        scopes: SCOPE_POINTER,
        accepts_count: true,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::PointerClick,
        name: "click",
        aliases: &[],
        summary: "Click at Pointer cursor",
        description: "Dispatch a left click, open link in a new tab, or right-click at the Pointer position.",
        args: POINTER_CLICK_ARGS,
        scopes: SCOPE_POINTER,
        accepts_count: false,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::PointerSnap,
        name: "snap",
        aliases: &[],
        summary: "Snap pointer to nearest element",
        description: "Move the Pointer cursor to the nearest clickable element.",
        args: &[],
        scopes: SCOPE_POINTER,
        accepts_count: false,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::CaretMove,
        name: "caret-move",
        aliases: &["move"],
        summary: "Move caret",
        description: "Move the caret by character, word, line, or paragraph boundary (supports counts).",
        args: CARET_MOVE_ARGS,
        scopes: SCOPE_CARET_BOTH,
        accepts_count: true,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::CaretActivate,
        name: "activate",
        aliases: &[],
        summary: "Activate element or link at caret",
        description: "Click the page at the caret or open the link at the caret in the text reader.",
        args: TARGET_ARGS,
        scopes: SCOPE_CARET_BOTH,
        accepts_count: false,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::CaretRightClick,
        name: "right-click",
        aliases: &[],
        summary: "Right-click at caret",
        description: "Dispatch a right-click at the caret position.",
        args: &[],
        scopes: SCOPE_CARET,
        accepts_count: false,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::InsertClick,
        name: "insert-click",
        aliases: &[],
        summary: "Click and enter Insert mode",
        description: "Left-click at the pointer/caret position and enter Insert mode if editable.",
        args: &[],
        scopes: SCOPE_POINTER_AND_CARET,
        accepts_count: false,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::ToggleVisual,
        name: "toggle-visual",
        aliases: &[],
        summary: "Toggle Visual (character) selection",
        description: "Start or stop character-wise Visual selection extending with motions.",
        args: &[],
        scopes: SCOPE_POINTER_AND_CARETS,
        accepts_count: false,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::ToggleVisualLine,
        name: "toggle-visual-line",
        aliases: &[],
        summary: "Toggle V-Line (line) selection",
        description: "Start or stop line-wise Visual Line selection extending with motions.",
        args: &[],
        scopes: SCOPE_POINTER_AND_CARETS,
        accepts_count: false,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::ModeJump,
        name: "jump",
        aliases: &[],
        summary: "Incremental jump in current mode",
        description: "Start incremental text jump to reposition the Pointer cursor or Caret.",
        args: &[],
        scopes: SCOPE_POINTER_AND_CARETS,
        accepts_count: false,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::SwitchToPointer,
        name: "to-pointer",
        aliases: &[],
        summary: "Switch to Pointer mode",
        description: "Switch from Caret mode to Pointer mode.",
        args: &[],
        scopes: SCOPE_CARET,
        accepts_count: false,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::SwitchToCaret,
        name: "to-caret",
        aliases: &[],
        summary: "Switch to Caret mode",
        description: "Switch from Pointer mode to Caret text mode.",
        args: &[],
        scopes: SCOPE_POINTER,
        accepts_count: false,
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::Yank,
        name: "yank",
        aliases: &[],
        summary: "Copy selection, link, or article",
        description: "Copy the active selection, element/link under pointer or caret, or article markdown (in text reader).",
        args: &[],
        scopes: SCOPE_YANK_MODES,
        accepts_count: false,
        available: always,
        show_in_picker: false,
    },
];

pub fn command_spec(id: CommandId) -> &'static CommandSpec {
    ALL_COMMANDS
        .iter()
        .find(|s| s.id == id)
        .expect("every CommandId has a CommandSpec entry")
}

pub fn available_commands(ctx: &AppContext) -> Vec<&'static CommandSpec> {
    ALL_COMMANDS
        .iter()
        .filter(|s| s.show_in_picker && (s.available)(ctx))
        .collect()
}

pub fn find_command_exact(token: &str, ctx: &AppContext) -> Option<&'static CommandSpec> {
    let q = token.trim().to_ascii_lowercase();
    if q.is_empty() {
        return None;
    }
    ALL_COMMANDS.iter().find(|s| {
        s.show_in_picker
            && (s.available)(ctx)
            && (s.name.eq_ignore_ascii_case(&q)
                || s.aliases.iter().any(|a| a.eq_ignore_ascii_case(&q)))
    })
}

pub fn parse_command_for_scope(
    scope: BindingScope,
    raw: &str,
) -> Result<(CommandId, String, &'static str), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("empty command in [keys.{}]", scope.config_name()));
    }
    let (token, arg_raw) = trimmed
        .split_once(char::is_whitespace)
        .map(|(c, a)| (c, a.trim()))
        .unwrap_or((trimmed, ""));

    let matches_name = |s: &CommandSpec| {
        s.name.eq_ignore_ascii_case(token)
            || s.aliases.iter().any(|a| a.eq_ignore_ascii_case(token))
    };

    let spec = ALL_COMMANDS
        .iter()
        .find(|s| matches_name(s) && scope.accepts_command_scopes(s.scopes))
        .ok_or_else(|| {
            if ALL_COMMANDS.iter().any(matches_name) {
                format!(
                    "command {token:?} is not valid in [keys.{}]",
                    scope.config_name()
                )
            } else {
                format!(
                    "unknown command {token:?} in [keys.{}]",
                    scope.config_name()
                )
            }
        })?;

    validate_command_args(spec, scope, token, arg_raw)
}

fn validate_command_args(
    spec: &CommandSpec,
    scope: BindingScope,
    token: &str,
    arg_raw: &str,
) -> Result<(CommandId, String, &'static str), String> {
    if spec.args.is_empty() {
        if !arg_raw.is_empty() {
            return Err(format!(
                "command {token:?} does not accept arguments in [keys.{}]: {arg_raw:?}",
                scope.config_name()
            ));
        }
        return Ok((spec.id, String::new(), ""));
    }

    if spec.args.len() != 1 || spec.args[0].choices.is_empty() {
        return Ok((spec.id, arg_raw.to_string(), ""));
    }

    let arg_spec = &spec.args[0];
    let valid_choices = || {
        arg_spec
            .choices
            .iter()
            .map(|c| c.value)
            .collect::<Vec<_>>()
            .join("|")
    };
    if arg_raw.is_empty() {
        if arg_spec.required {
            return Err(format!(
                "command {token:?} requires argument <{}> in [keys.{}]",
                valid_choices(),
                scope.config_name()
            ));
        }
        return Ok((spec.id, String::new(), ""));
    }
    let choice = arg_spec.choices.iter().find(|c| {
        c.value.eq_ignore_ascii_case(arg_raw)
            || c.aliases.iter().any(|a| a.eq_ignore_ascii_case(arg_raw))
    });
    match choice {
        Some(ch) => Ok((spec.id, ch.value.to_string(), ch.value)),
        None => Err(format!(
            "invalid argument {arg_raw:?} for {token:?} in [keys.{}] (expected {})",
            scope.config_name(),
            valid_choices()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_commands_by_app_context() {
        let base = AppContext::default();
        let base_ids: Vec<CommandId> = available_commands(&base)
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert!(base_ids.contains(&CommandId::Quit));
        assert!(base_ids.contains(&CommandId::Reader));
        assert!(!base_ids.contains(&CommandId::OpenCommandPicker));
        assert!(!base_ids.contains(&CommandId::YankSelection));
        assert!(!base_ids.contains(&CommandId::ExitReaderOverlay));
        assert!(!base_ids.contains(&CommandId::TabNext));
        assert!(!base_ids.contains(&CommandId::FindNext));
    }

    #[test]
    fn finds_exact_command_by_name_or_alias() {
        let ctx = AppContext::default();
        assert_eq!(find_command_exact("q", &ctx).unwrap().id, CommandId::Quit);
        assert_eq!(
            find_command_exact("shortcuts", &ctx).unwrap().id,
            CommandId::Shortcuts
        );
        assert_eq!(
            find_command_exact("help", &ctx).unwrap().id,
            CommandId::Help
        );
        assert!(find_command_exact("actions", &ctx).is_none());
    }

    #[test]
    fn parses_and_validates_commands_per_scope() {
        assert_eq!(
            parse_command_for_scope(BindingScope::Normal, "scroll down").unwrap(),
            (CommandId::Scroll, "down".into(), "down")
        );
        assert_eq!(
            parse_command_for_scope(BindingScope::Pointer, "move left").unwrap(),
            (CommandId::PointerMove, "left".into(), "left")
        );
        assert_eq!(
            parse_command_for_scope(BindingScope::Caret, "toggle-visual").unwrap(),
            (CommandId::ToggleVisual, String::new(), "")
        );
        assert_eq!(
            parse_command_for_scope(BindingScope::ReaderCaret, "toggle-visual-line").unwrap(),
            (CommandId::ToggleVisualLine, String::new(), "")
        );
        assert!(parse_command_for_scope(BindingScope::Insert, "scroll down").is_err());
        assert!(parse_command_for_scope(BindingScope::Normal, "scroll sideways").is_err());
    }
}
