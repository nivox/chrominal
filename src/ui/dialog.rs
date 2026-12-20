use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;

use crate::ui::sanitize;

#[derive(Debug, Clone)]
pub struct DialogState {
    pub kind: String,
    pub message: String,
    pub prompt_text: String,
}

impl DialogState {
    pub fn new(kind: String, message: String, default_prompt: String) -> Self {
        Self {
            kind,
            message,
            prompt_text: default_prompt,
        }
    }

    pub fn is_prompt(&self) -> bool {
        self.kind == "prompt"
    }

    pub fn is_chrome_launch(&self) -> bool {
        self.kind == "chrome_launch"
    }
}

pub fn render_dialog(frame: &mut Frame, area: Rect, dialog: &DialogState) {
    let w = area.width.clamp(32, 64).min(area.width);
    let h = if dialog.is_prompt() || dialog.is_chrome_launch() {
        9
    } else {
        7
    }
    .min(area.height);
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    let modal = Rect::new(x, y, w, h);

    let bg = Color::Rgb(30, 34, 44);
    frame.render_widget(Clear, modal);

    let title = if dialog.is_chrome_launch() {
        " Open Chrome GUI ".to_string()
    } else {
        format!(" JavaScript {} ", sanitize(&dialog.kind))
    };
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(Style::default().bg(bg).fg(Color::White))
        .border_style(Style::default().fg(Color::Rgb(230, 180, 65)).bg(bg));

    let mut lines = vec![
        Line::styled(
            sanitize(&dialog.message),
            Style::default().fg(Color::White).bg(bg),
        ),
        Line::styled("", Style::default().bg(bg)),
    ];
    if dialog.is_prompt() {
        lines.push(Line::from(vec![
            Span::styled("> ", Style::default().fg(Color::Rgb(110, 180, 255)).bg(bg)),
            Span::styled(
                dialog.prompt_text.clone(),
                Style::default()
                    .fg(Color::White)
                    .bg(Color::Rgb(45, 52, 66))
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        lines.push(Line::styled("", Style::default().bg(bg)));
    }
    lines.push(Line::styled(
        "[Enter] Accept   [Esc] Dismiss",
        Style::default().fg(Color::Rgb(150, 165, 190)).bg(bg),
    ));

    let para = Paragraph::new(lines)
        .block(block)
        .wrap(Wrap { trim: false })
        .style(Style::default().bg(bg));
    frame.render_widget(para, modal);
}

pub fn render_help(frame: &mut Frame, area: Rect) {
    let w = area.width.clamp(40, 76).min(area.width);
    let h = area.height.clamp(8, 22).min(area.height);
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    let modal = Rect::new(x, y, w, h);

    let bg = Color::Rgb(26, 30, 38);
    frame.render_widget(Clear, modal);

    let block = Block::default()
        .title(" Chrominal Help (Esc to close) ")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(Style::default().bg(bg).fg(Color::White))
        .border_style(Style::default().fg(Color::Rgb(100, 145, 220)).bg(bg));

    let lines = vec![
        Line::styled(
            "  h/j/k/l, Ctrl-d/u, gg/G Scroll page (counts supported)",
            Style::default().bg(bg),
        ),
        Line::styled(
            "  H / L, r / R          History back/forward, reload",
            Style::default().bg(bg),
        ),
        Line::styled(
            "  o / O, / / ?, n / N   Open URL, find in page",
            Style::default().bg(bg),
        ),
        Line::styled(
            "  f/F, d/D, yf, gi, gl  Link jump, all hints, focus input, link picker",
            Style::default().bg(bg),
        ),
        Line::styled(
            "  v / c, V / C          Incremental jump Visual / Caret, direct V / C",
            Style::default().bg(bg),
        ),
        Line::styled(
            "  gO, ]h / [h           Outline picker, next/prev heading",
            Style::default().bg(bg),
        ),
        Line::styled(
            "  gr / gR               TUI text reader / HTML overlay (Ctrl-G $EDITOR)",
            Style::default().bg(bg),
        ),
        Line::styled(
            "  i / b                 Insert (Ctrl-G $EDITOR) / Browser (Esc exit)",
            Style::default().bg(bg),
        ),
        Line::styled(
            "  T, t, x, gt/gT        Tab picker, new/close/switch tab",
            Style::default().bg(bg),
        ),
        Line::styled(
            "  yy, p / P             Yank URL / open clipboard URL",
            Style::default().bg(bg),
        ),
        Line::styled(
            "  + / - / 0             Zoom in / out / reset",
            Style::default().bg(bg),
        ),
        Line::styled("  :bm, :cookies, :chrome", Style::default().bg(bg)),
    ];

    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .style(Style::default().bg(bg)),
        modal,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_state_tracks_kind() {
        let d = DialogState::new("prompt".into(), "Enter name".into(), "alice".into());
        assert!(d.is_prompt());
        assert_eq!(d.prompt_text, "alice");
    }
}
