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
pub struct AppContext {
    pub mode: Mode,
    pub overlay: OverlayKind,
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
            has_active_tab: true,
            multiple_tabs: false,
            has_selection: false,
            reader_overlay_active: false,
            has_last_search: false,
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
    OpenChrome,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Help,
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

pub const ALL_COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: CommandId::OpenCommandPicker,
        name: "commands",
        aliases: &[],
        summary: "Open the command picker",
        description: "Open the fuzzy command picker showing commands available in the current context.",
        args: &[],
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
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::TabNew,
        name: "tabnew",
        aliases: &["t"],
        summary: "Open a new tab",
        description: "Open a new tab with the given URL or search query, or a blank tab if omitted.",
        args: TABNEW_ARGS,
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
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::Scroll,
        name: "scroll",
        aliases: &[],
        summary: "Scroll the page",
        description: "Scroll the active viewport by a relative offset.",
        args: &[],
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::ScrollHalfPage,
        name: "scroll-half",
        aliases: &[],
        summary: "Scroll half a page",
        description: "Scroll the active viewport up or down by half a page.",
        args: &[],
        available: always,
        show_in_picker: false,
    },
    CommandSpec {
        id: CommandId::ScrollTop,
        name: "scroll-top",
        aliases: &[],
        summary: "Scroll to the top of the page",
        description: "Jump to the top of the active document or reader overlay.",
        args: &[],
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::ScrollBottom,
        name: "scroll-bottom",
        aliases: &[],
        summary: "Scroll to the bottom of the page",
        description: "Jump to the bottom of the active document or reader overlay.",
        args: &[],
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::Find,
        name: "find",
        aliases: &[],
        summary: "Search in the current page",
        description: "Open the live in-page search picker.",
        args: &[],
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
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::EnterPointer,
        name: "pointer",
        aliases: &[],
        summary: "Enter Pointer mode",
        description: "Enter keyboard-driven mouse pointer mode at the last pointer position.",
        args: &[],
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
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::JumpToVisual,
        name: "visual",
        aliases: &[],
        summary: "Jump and enter Visual selection",
        description: "Start incremental text jump and begin character-wise Visual selection at the match.",
        args: &[],
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::JumpToVisualLine,
        name: "visual-line",
        aliases: &[],
        summary: "Jump and enter Visual Line selection",
        description: "Start incremental text jump and begin line-wise Visual selection at the match.",
        args: &[],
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
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::TogglePerfBar,
        name: "perfbar",
        aliases: &[],
        summary: "Toggle the performance info bar",
        description: "Show or hide a 1-row performance bar above the status bar and resize the viewport.\n\n## Fields\n\n- **Format** (`PNG` / `JPG <q>%`) — Active screencast image format and JPEG quality. Suffixes: `auto` when `--format auto` switches dynamically, `whole` when whole-frame fallback is active.\n- **FPS** (`<n> fps`) — Non-noop frames rendered to the terminal over a rolling 1-second window. Decays to `0 fps` when idle.\n- **Render tier** (`<dpr>x 1/<n>`) — Effective Chrome render DPR and `everyNthFrame` subsampling ratio.\n- **Layers** (`keep` / `shift` / `repl`) — Percentage of viewport pixel area left untouched in place (`keep`), repositioned via Kitty `a=p` during scroll (`shift`), or newly uploaded (`repl`). When idle, displays `idle (...)` with the last non-noop frame's breakdown.\n- **Compositor** (`<mode> <n>p`) — Update mode (`delta`, `scroll_delta`, `whole_rgb`, `whole_png`) and live Kitty placement count (max 96).",
        args: &[],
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
        available: always,
        show_in_picker: true,
    },
    CommandSpec {
        id: CommandId::Help,
        name: "help",
        aliases: &[],
        summary: "Show help overlay",
        description: "Display the keyboard shortcuts and commands help modal.",
        args: &[],
        available: always,
        show_in_picker: true,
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

        let rich = AppContext {
            has_selection: true,
            reader_overlay_active: true,
            multiple_tabs: true,
            has_last_search: true,
            ..base
        };
        let rich_ids: Vec<CommandId> = available_commands(&rich)
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert!(rich_ids.contains(&CommandId::YankSelection));
        assert!(rich_ids.contains(&CommandId::ExitReaderOverlay));
        assert!(rich_ids.contains(&CommandId::TabNext));
        assert!(rich_ids.contains(&CommandId::FindNext));
    }

    #[test]
    fn finds_exact_command_by_name_or_alias() {
        let ctx = AppContext::default();
        assert_eq!(find_command_exact("q", &ctx).unwrap().id, CommandId::Quit);
        assert_eq!(
            find_command_exact("BM", &ctx).unwrap().id,
            CommandId::Bookmark
        );
        assert!(find_command_exact("yank-selection", &ctx).is_none());
    }
}
