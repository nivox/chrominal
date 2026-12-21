use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::input::mode::{Mode, SelectionMode};
use crate::ui::prompt::PromptState;
use crate::ui::sanitize;

const SPINNER: &[char] = &['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

pub struct TopBarInfo<'a> {
    pub title: &'a str,
    pub url: &'a str,
    pub loading: bool,
    pub spinner_tick: usize,
    pub zoom_pct: u16,
    pub tab_index: usize,
    pub tab_count: usize,
}

pub struct BottomBarInfo<'a> {
    pub mode: Mode,
    pub selection: SelectionMode,
    pub pending_keys: &'a str,
    pub prompt: Option<&'a PromptState>,
    pub right_info: &'a str,
}

pub fn render_top_bar(frame: &mut Frame, area: Rect, info: &TopBarInfo<'_>) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let bar_bg = Color::Rgb(30, 34, 42);
    let title = sanitize(info.title);
    let url = sanitize(info.url);

    let mut right = String::new();
    if info.zoom_pct != 100 {
        right.push_str(&format!(" {}% ", info.zoom_pct));
    }
    right.push_str(&format!(
        " [{}/{}] ",
        info.tab_index + 1,
        info.tab_count.max(1)
    ));

    let spinner_prefix = if info.loading {
        format!("{} ", SPINNER[info.spinner_tick % SPINNER.len()])
    } else {
        " ".to_string()
    };

    let left_raw = if title.is_empty() {
        format!("{spinner_prefix}{url}")
    } else {
        format!("{spinner_prefix}{title} — {url}")
    };

    let width = area.width as usize;
    let right_len = right.chars().count();
    let max_left = width.saturating_sub(right_len);
    let left = truncate_chars(&left_raw, max_left);
    let pad = width.saturating_sub(left.chars().count() + right_len);

    let line = Line::from(vec![
        Span::styled(
            left,
            Style::default().fg(Color::Rgb(220, 224, 232)).bg(bar_bg),
        ),
        Span::styled(" ".repeat(pad), Style::default().bg(bar_bg)),
        Span::styled(
            right,
            Style::default().fg(Color::Rgb(140, 160, 190)).bg(bar_bg),
        ),
    ]);
    frame.render_widget(Paragraph::new(line), area);
}

pub fn render_bottom_bar(frame: &mut Frame, area: Rect, info: &BottomBarInfo<'_>) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let bar_bg = Color::Rgb(24, 27, 34);
    let width = area.width as usize;

    if let Some(prompt) = info.prompt {
        let prefix = prompt.prefix();
        let text = format!("{prefix}{}", prompt.text);
        let clipped = truncate_chars(&text, width);
        let pad = width.saturating_sub(clipped.chars().count());
        let line = Line::from(vec![
            Span::styled(clipped, Style::default().fg(Color::White).bg(bar_bg)),
            Span::styled(" ".repeat(pad), Style::default().bg(bar_bg)),
        ]);
        frame.render_widget(Paragraph::new(line), area);
        let cursor_x = area.x
            + (prefix.chars().count() + prompt.cursor_chars()).min(width.saturating_sub(1)) as u16;
        frame.set_cursor_position((cursor_x, area.y));
        return;
    }

    let (badge_text, badge_bg) = match (info.mode, info.selection) {
        (Mode::Normal, _) => (" NORMAL ", Color::Rgb(45, 110, 210)),
        (Mode::Pointer, SelectionMode::None) => (" POINTER ", Color::Rgb(130, 110, 215)),
        (Mode::Pointer, SelectionMode::Char) => (" POINTER · VISUAL ", Color::Rgb(165, 65, 195)),
        (Mode::Pointer, SelectionMode::Line) => (" POINTER · V-LINE ", Color::Rgb(165, 65, 195)),
        (Mode::Caret, SelectionMode::None) => (" CARET ", Color::Rgb(45, 175, 195)),
        (Mode::Caret, SelectionMode::Char) => (" VISUAL ", Color::Rgb(165, 65, 195)),
        (Mode::Caret, SelectionMode::Line) => (" V-LINE ", Color::Rgb(165, 65, 195)),
        (Mode::Hints, _) => (" HINTS ", Color::Rgb(210, 165, 35)),
        (Mode::Jump, _) => (" JUMP ", Color::Rgb(220, 125, 40)),
        (Mode::Insert, _) => (" INSERT ", Color::Rgb(45, 160, 85)),
        (Mode::Browser, _) => (" BROWSER ", Color::Rgb(200, 55, 65)),
    };

    let mid = if info.pending_keys.is_empty() {
        String::new()
    } else {
        format!("  {}", info.pending_keys)
    };
    let right = format!(" {} ", sanitize(info.right_info));

    let badge_len = badge_text.chars().count();
    let mid_len = mid.chars().count();
    let right_len = right.chars().count();
    let used = badge_len + mid_len + right_len;
    let pad = width.saturating_sub(used);

    let line = Line::from(vec![
        Span::styled(
            badge_text,
            Style::default()
                .fg(Color::Black)
                .bg(badge_bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            mid,
            Style::default().fg(Color::Rgb(230, 210, 120)).bg(bar_bg),
        ),
        Span::styled(" ".repeat(pad), Style::default().bg(bar_bg)),
        Span::styled(
            right,
            Style::default().fg(Color::Rgb(180, 190, 205)).bg(bar_bg),
        ),
    ]);
    frame.render_widget(Paragraph::new(line), area);
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    if max_chars <= 1 {
        return s.chars().take(max_chars).collect();
    }
    let mut out: String = s.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}
