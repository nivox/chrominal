use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;

use crate::input::commands::{BindingScope, CommandId};
use crate::input::keymap::Keymap;
use crate::ui::reader::markdown::render_markdown_lines;

fn key_or(km: &Keymap, scope: BindingScope, cmd: CommandId, args: &str, fallback: &str) -> String {
    let k = km
        .primary_key(scope, cmd, args)
        .unwrap_or_else(|| fallback.to_string());
    format!("`{k}`")
}

pub fn build_help_markdown(km: &Keymap) -> String {
    use BindingScope::{Browser, Caret, Insert, Normal, Pointer, ReaderHtml, ReaderText};

    let n_down = key_or(km, Normal, CommandId::Scroll, "down", "unbound");
    let n_up = key_or(km, Normal, CommandId::Scroll, "up", "unbound");
    let n_hdown = key_or(km, Normal, CommandId::ScrollHalfPage, "down", "unbound");
    let n_hup = key_or(km, Normal, CommandId::ScrollHalfPage, "up", "unbound");
    let n_top = key_or(km, Normal, CommandId::ScrollTop, "", "unbound");
    let n_bot = key_or(km, Normal, CommandId::ScrollBottom, "", "unbound");
    let n_back = key_or(km, Normal, CommandId::HistoryBack, "", "unbound");
    let n_fwd = key_or(km, Normal, CommandId::HistoryForward, "", "unbound");
    let n_open = key_or(km, Normal, CommandId::Open, "", ":open");
    let n_open_tab = key_or(km, Normal, CommandId::TabNew, "--picker", ":tabnew");

    let n_jump = key_or(km, Normal, CommandId::LinkJump, "", "unbound");
    let n_jump_tab = key_or(km, Normal, CommandId::LinkJump, "new-tab", "unbound");
    let n_hints = key_or(km, Normal, CommandId::Hints, "", "unbound");
    let n_hints_tab = key_or(km, Normal, CommandId::Hints, "new-tab", "unbound");
    let n_links = key_or(km, Normal, CommandId::LinkPicker, "", "unbound");

    let n_find = key_or(km, Normal, CommandId::Find, "", "unbound");
    let n_outline = key_or(km, Normal, CommandId::OutlinePicker, "", "unbound");
    let n_hnext = key_or(km, Normal, CommandId::JumpHeadingNext, "", "unbound");
    let n_hprev = key_or(km, Normal, CommandId::JumpHeadingPrev, "", "unbound");

    let n_focus_in = key_or(km, Normal, CommandId::FocusInput, "", "unbound");
    let n_insert = key_or(km, Normal, CommandId::EnterInsert, "", "unbound");
    let i_editor = key_or(km, Insert, CommandId::OpenExternalEditor, "", "unbound");
    let i_exit = key_or(km, Insert, CommandId::ExitMode, "", "Esc");
    let n_browser = key_or(km, Normal, CommandId::EnterBrowser, "", "unbound");
    let b_exit = key_or(km, Browser, CommandId::ExitMode, "", "Esc");

    let n_caret = key_or(km, Normal, CommandId::JumpToCaret, "", "unbound");
    let n_visual = key_or(km, Normal, CommandId::JumpToVisual, "", "unbound");
    let n_vline = key_or(km, Normal, CommandId::JumpToVisualLine, "", "unbound");
    let c_left = key_or(km, Caret, CommandId::CaretMove, "char-left", "h");
    let c_down = key_or(km, Caret, CommandId::CaretMove, "line-down", "j");
    let c_up = key_or(km, Caret, CommandId::CaretMove, "line-up", "k");
    let c_right = key_or(km, Caret, CommandId::CaretMove, "char-right", "l");
    let c_wnext = key_or(km, Caret, CommandId::CaretMove, "word-next", "w");
    let c_wprev = key_or(km, Caret, CommandId::CaretMove, "word-prev", "b");
    let c_yank = key_or(km, Caret, CommandId::Yank, "", "unbound");
    let n_yank_url = key_or(km, Normal, CommandId::YankUrl, "", "unbound");

    let n_ptr_jump = key_or(km, Normal, CommandId::JumpToPointer, "", "unbound");
    let n_ptr = key_or(km, Normal, CommandId::EnterPointer, "", "unbound");
    let p_click = key_or(km, Pointer, CommandId::PointerClick, "", "Enter");
    let p_rclick = key_or(km, Pointer, CommandId::PointerClick, "right", "unbound");
    let p_snap = key_or(km, Pointer, CommandId::PointerSnap, "", "unbound");

    let n_rtext = key_or(km, Normal, CommandId::Reader, "text", ":reader text");
    let n_rhtml = key_or(km, Normal, CommandId::Reader, "html", ":reader html");
    let rt_find = key_or(km, ReaderText, CommandId::Find, "", "unbound");
    let rt_editor = key_or(km, ReaderText, CommandId::OpenExternalEditor, "", "unbound");
    let rt_to_html = key_or(km, ReaderText, CommandId::Reader, "html", "Tab");
    let rh_to_text = key_or(km, ReaderHtml, CommandId::Reader, "text", "Tab");

    let n_tab_new = key_or(km, Normal, CommandId::TabNew, "", ":tabnew");
    let n_tab_close = key_or(km, Normal, CommandId::TabClose, "", ":tabclose");
    let n_tab_next = key_or(km, Normal, CommandId::TabNext, "", "unbound");
    let n_tab_prev = key_or(km, Normal, CommandId::TabPrev, "", "unbound");
    let n_tab_pick = key_or(km, Normal, CommandId::TabPicker, "", "unbound");
    let n_cmd = key_or(km, Normal, CommandId::OpenCommandPicker, "", ":");

    format!(
        r#"# Chrominal Quick Guide

Chrominal is a modal browser: you start in **Normal** mode where keys control the browser, and switch modes when you want to type, select text, or hand keys directly to a web app. Press `Esc` from almost anywhere to return to Normal mode.

## Moving & Clicking

- **Scroll** with {n_down} / {n_up}, half-page with {n_hdown} / {n_hup}, or jump to top/bottom with {n_top} / {n_bot}. Use {n_back} / {n_fwd} for history and {n_open} / {n_open_tab} to open a URL, search, or bookmark.
- **Jump to links** ({n_jump} / {n_jump_tab}) by typing part of the link text. Use {n_hints} / {n_hints_tab} when you want letter hints on every clickable element (including buttons and icons), or {n_links} to fuzzy-search all links on the page.
- **Search & skim** with {n_find} (live preview picker), {n_outline} (document outline), and {n_hnext} / {n_hprev} (next/previous heading).

## Typing & Interactive Web Apps

- **Insert mode** ({n_focus_in} or {n_insert}) is for form fields and text boxes. Press {i_editor} to edit the active field in `$EDITOR`, and {i_exit} to blur the field and return to Normal mode.
- **Browser mode** ({n_browser}) forwards *all* keys straight to the page — use this for keyboard-heavy apps like Gmail, GitHub, or Figma. Press {b_exit} to take back control.

## Selecting Text & Precise Clicking

- **Caret & Visual** ({n_caret}, {n_visual}, {n_vline}) jump to any word on the page so you can move like Vim ({c_left}/{c_down}/{c_up}/{c_right}, {c_wnext}/{c_wprev}), select text, and copy it with {c_yank} (or copy the current URL with {n_yank_url}).
- **Pointer mode** ({n_ptr_jump} / {n_ptr}) moves a keyboard cursor for canvases, hover menus, or custom controls ({p_click} clicks, {p_rclick} right-clicks, {p_snap} snaps to the nearest clickable element).

## Reader Mode

- Press {n_rtext} for the native **Text Reader** (terminal-rendered Markdown with Vim caret/selection, {rt_find} search, and {rt_editor} to open in `$EDITOR`) or {n_rhtml} for the in-page **HTML Reader** overlay.
- Press {rt_to_html} (Text → HTML) or {rh_to_text} (HTML → Text) to switch between views while keeping your reading position.

## Tabs, Commands & Customization

- Manage tabs with {n_tab_new} (new), {n_tab_close} (close), {n_tab_next} / {n_tab_prev} (cycle), and {n_tab_pick} (fuzzy switcher with live thumbnails).
- Press {n_cmd} in any mode except Insert and Browser to open the context-aware command palette.
- Run `:shortcuts` to search every action, argument, and active keybinding across all modes. Shortcuts and defaults can be customized in `config.toml`."#
    )
}

#[derive(Debug, Clone)]
pub struct HelpState {
    pub markdown: String,
    pub scroll: usize,
    pub pending_g: bool,
    pub last_max_scroll: usize,
    pub last_page_height: usize,
}

impl HelpState {
    pub fn new(keymap: &Keymap) -> Self {
        Self {
            markdown: build_help_markdown(keymap),
            scroll: 0,
            pending_g: false,
            last_max_scroll: 0,
            last_page_height: 10,
        }
    }

    pub fn scroll_by(&mut self, delta: isize) {
        let next = (self.scroll as isize + delta).max(0) as usize;
        self.scroll = next.min(self.last_max_scroll);
    }

    pub fn scroll_top(&mut self) {
        self.scroll = 0;
    }

    pub fn scroll_bottom(&mut self) {
        self.scroll = self.last_max_scroll;
    }

    pub fn half_page(&self) -> isize {
        (self.last_page_height / 2).max(1) as isize
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect) {
        let w = area.width.saturating_sub(4).clamp(44, 88).min(area.width);
        let h = area.height.saturating_sub(2).clamp(10, 34).min(area.height);
        let x = area.x + area.width.saturating_sub(w) / 2;
        let y = area.y + area.height.saturating_sub(h) / 2;
        let modal = Rect::new(x, y, w, h);

        let bg = Color::Rgb(24, 28, 36);
        let border_fg = Color::Rgb(100, 145, 220);
        frame.render_widget(Clear, modal);

        let block = Block::default()
            .title(" Chrominal Quick Guide ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .style(Style::default().bg(bg).fg(Color::White))
            .border_style(Style::default().fg(border_fg).bg(bg));

        let inner = block.inner(modal);
        let padded = Rect {
            x: inner.x.saturating_add(1),
            y: inner.y,
            width: inner.width.saturating_sub(2).max(1),
            height: inner.height,
        };

        let lines = render_markdown_lines(&self.markdown, padded.width, bg);
        let max_scroll = lines.len().saturating_sub(padded.height as usize);
        self.last_max_scroll = max_scroll;
        self.last_page_height = padded.height.max(1) as usize;
        self.scroll = self.scroll.min(max_scroll);

        let pos = if max_scroll == 0 {
            String::new()
        } else if self.scroll == 0 {
            " Top".to_string()
        } else if self.scroll >= max_scroll {
            " Bot".to_string()
        } else {
            format!(" {:>2}%", (self.scroll * 100) / max_scroll)
        };
        let footer =
            format!(" j/k: scroll · Ctrl-d/u: page · gg/G: top/bottom · Esc/q: close{pos} ");
        let block = block.title_bottom(Line::styled(
            footer,
            Style::default().fg(Color::Rgb(150, 165, 190)).bg(bg),
        ));

        frame.render_widget(block, modal);
        let para = Paragraph::new(lines)
            .scroll((self.scroll as u16, 0))
            .style(Style::default().bg(bg));
        frame.render_widget(para, padded);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{KeyBindingValue, KeysConfig};

    #[test]
    fn help_markdown_includes_sections_and_default_keys() {
        let km = Keymap::defaults();
        let md = build_help_markdown(&km);
        for heading in [
            "# Chrominal Quick Guide",
            "## Moving & Clicking",
            "## Typing & Interactive Web Apps",
            "## Selecting Text & Precise Clicking",
            "## Reader Mode",
            "## Tabs, Commands & Customization",
        ] {
            assert!(md.contains(heading), "missing heading: {heading}");
        }
        assert!(md.contains("`gr`"));
        assert!(md.contains("`gR`"));
        assert!(md.contains("`:shortcuts`"));
    }

    #[test]
    fn help_markdown_reflects_custom_keybindings() {
        let mut cfg = KeysConfig::default();
        cfg.normal
            .insert("zr".into(), KeyBindingValue::Command("reader text".into()));
        cfg.normal.insert("gr".into(), KeyBindingValue::Unbind);
        cfg.normal.insert("f".into(), KeyBindingValue::Unbind);

        let km = Keymap::from_config(&cfg).unwrap();
        let md = build_help_markdown(&km);
        assert!(md.contains("`zr`"));
        assert!(!md.contains("`gr`"));
        assert!(md.contains("`unbound`"));
    }

    #[test]
    fn help_state_scroll_clamps() {
        let mut h = HelpState::new(&Keymap::defaults());
        h.last_max_scroll = 10;
        h.scroll_by(5);
        assert_eq!(h.scroll, 5);
        h.scroll_by(20);
        assert_eq!(h.scroll, 10);
        h.scroll_by(-30);
        assert_eq!(h.scroll, 0);
        h.scroll_bottom();
        assert_eq!(h.scroll, 10);
        h.scroll_top();
        assert_eq!(h.scroll, 0);
    }
}
