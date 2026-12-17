use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextMenuAction {
    OpenLinkNewTab(String),
    CopyText { notice: &'static str, text: String },
    Back,
    Forward,
    Reload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextMenuItem {
    pub label: &'static str,
    pub action: ContextMenuAction,
}

#[derive(Debug, Clone)]
pub struct ContextMenuState {
    pub anchor_col: u16,
    pub anchor_row: u16,
    pub items: Vec<ContextMenuItem>,
    pub selected: usize,
}

impl ContextMenuState {
    pub fn from_payload(payload: &str, col: u16, row: u16, page_url: &str) -> Self {
        let v: Value = serde_json::from_str(payload).unwrap_or(Value::Null);
        let href = v
            .get("href")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        let src = v
            .get("src")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        let selection = v
            .get("selection")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();

        let mut items = Vec::new();
        if !href.is_empty() {
            items.push(ContextMenuItem {
                label: "Open link in new tab",
                action: ContextMenuAction::OpenLinkNewTab(href.clone()),
            });
            items.push(ContextMenuItem {
                label: "Copy link address",
                action: ContextMenuAction::CopyText {
                    notice: "Copied link URL",
                    text: href,
                },
            });
        }
        if !src.is_empty() {
            items.push(ContextMenuItem {
                label: "Copy image address",
                action: ContextMenuAction::CopyText {
                    notice: "Copied image URL",
                    text: src,
                },
            });
        }
        if !selection.is_empty() {
            items.push(ContextMenuItem {
                label: "Copy",
                action: ContextMenuAction::CopyText {
                    notice: "Copied",
                    text: selection,
                },
            });
        }
        items.push(ContextMenuItem {
            label: "Back",
            action: ContextMenuAction::Back,
        });
        items.push(ContextMenuItem {
            label: "Forward",
            action: ContextMenuAction::Forward,
        });
        items.push(ContextMenuItem {
            label: "Reload",
            action: ContextMenuAction::Reload,
        });
        if !page_url.is_empty() {
            items.push(ContextMenuItem {
                label: "Copy page URL",
                action: ContextMenuAction::CopyText {
                    notice: "Copied URL",
                    text: page_url.to_string(),
                },
            });
        }

        Self {
            anchor_col: col,
            anchor_row: row,
            items,
            selected: 0,
        }
    }

    pub fn move_up(&mut self) {
        if !self.items.is_empty() {
            self.selected = if self.selected == 0 {
                self.items.len() - 1
            } else {
                self.selected - 1
            };
        }
    }

    pub fn move_down(&mut self) {
        if !self.items.is_empty() {
            self.selected = (self.selected + 1) % self.items.len();
        }
    }

    pub fn selected_action(&self) -> Option<ContextMenuAction> {
        self.items.get(self.selected).map(|i| i.action.clone())
    }

    pub fn rect(&self, area: Rect) -> Rect {
        let max_label = self.items.iter().map(|i| i.label.len()).max().unwrap_or(16) as u16;
        let w = (max_label + 4).clamp(20, 34).min(area.width);
        let h = (self.items.len() as u16 + 2).min(area.height);
        let x = area
            .x
            .saturating_add(self.anchor_col.min(area.width.saturating_sub(w)));
        let y = area
            .y
            .saturating_add(self.anchor_row.min(area.height.saturating_sub(h)));
        Rect::new(x, y, w, h)
    }

    pub fn hit_test(&self, area: Rect, col: u16, row: u16) -> Option<usize> {
        let r = self.rect(area);
        let inner_left = r.x.saturating_add(1);
        let inner_right = r.x.saturating_add(r.width.saturating_sub(1));
        let inner_top = r.y.saturating_add(1);
        let inner_bot = r.y.saturating_add(r.height.saturating_sub(1));
        if col >= inner_left && col < inner_right && row >= inner_top && row < inner_bot {
            let idx = (row - inner_top) as usize;
            if idx < self.items.len() {
                return Some(idx);
            }
        }
        None
    }

    pub fn render(&self, frame: &mut Frame, area: Rect) {
        let modal = self.rect(area);
        let bg = Color::Rgb(30, 34, 44);
        let sel_bg = Color::Rgb(55, 70, 96);
        let inner_w = modal.width.saturating_sub(2) as usize;

        frame.render_widget(Clear, modal);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .style(Style::default().bg(bg).fg(Color::White))
            .border_style(Style::default().fg(Color::Rgb(110, 145, 200)).bg(bg));

        let lines: Vec<Line<'_>> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let text = format!(" {:<width$}", item.label, width = inner_w.saturating_sub(1));
                if i == self.selected {
                    Line::styled(
                        text,
                        Style::default()
                            .fg(Color::White)
                            .bg(sel_bg)
                            .add_modifier(Modifier::BOLD),
                    )
                } else {
                    Line::styled(text, Style::default().fg(Color::Rgb(210, 218, 232)).bg(bg))
                }
            })
            .collect();

        frame.render_widget(
            Paragraph::new(lines)
                .block(block)
                .style(Style::default().bg(bg)),
            modal,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_contextual_items_and_clamps_rect() {
        let payload = r#"{"x":100,"y":50,"href":"https://example.com/a","src":"","selection":"hello","editable":false}"#;
        let mut menu = ContextMenuState::from_payload(payload, 95, 28, "https://example.com");
        assert_eq!(menu.items[0].label, "Open link in new tab");
        assert_eq!(menu.items[1].label, "Copy link address");
        assert_eq!(menu.items[2].label, "Copy");
        assert_eq!(menu.items[3].label, "Back");

        let area = Rect::new(0, 0, 100, 30);
        let r = menu.rect(area);
        assert!(r.x + r.width <= area.width);
        assert!(r.y + r.height <= area.height);
        assert_eq!(menu.hit_test(area, r.x + 1, r.y + 1), Some(0));
        assert_eq!(menu.hit_test(area, r.x + 1, r.y + 2), Some(1));
        assert_eq!(menu.hit_test(area, 0, 0), None);

        menu.move_down();
        assert_eq!(menu.selected, 1);
        menu.move_up();
        assert_eq!(menu.selected, 0);
        menu.move_up();
        assert_eq!(menu.selected, menu.items.len() - 1);
    }
}
