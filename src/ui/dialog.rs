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
