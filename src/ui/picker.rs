use std::collections::HashMap;

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Wrap};
use ratatui::Frame;

use crate::tabs::CachedThumb;
use crate::term::graphics::{self, LocalTransfer};
use crate::ui::fuzzy;
use crate::ui::sanitize;

pub const PREVIEW_Z: i32 = -1;
const PREVIEW_IMAGE_ID_BASE: u32 = 900_000;

#[derive(Debug, Clone)]
pub struct PickerItem<T> {
    pub id: T,
    pub title: String,
    pub subtitle: String,
    pub active_marker: bool,
    pub thumbnail: Option<CachedThumb>,
    pub preview_text: Option<String>,
}

pub struct PickerState<T> {
    pub heading: String,
    pub query: String,
    pub items: Vec<PickerItem<T>>,
    pub filtered: Vec<(usize, Vec<usize>)>,
    pub selected: usize,
    pub show_subtitle_in_list: bool,
    pub show_preview: bool,
    pub highlight_query_in_preview: bool,
    uploaded_previews: HashMap<usize, u32>,
    next_preview_id: u32,
    last_placed_item: Option<usize>,
}

impl<T: Clone> PickerState<T> {
    pub fn new(heading: impl Into<String>, items: Vec<PickerItem<T>>) -> Self {
        let mut s = Self {
            heading: heading.into(),
            query: String::new(),
            items,
            filtered: Vec::new(),
            selected: 0,
            show_subtitle_in_list: true,
            show_preview: true,
            highlight_query_in_preview: false,
            uploaded_previews: HashMap::new(),
            next_preview_id: PREVIEW_IMAGE_ID_BASE,
            last_placed_item: None,
        };
        s.refilter();
        s
    }

    pub fn with_compact_list(mut self) -> Self {
        self.show_subtitle_in_list = false;
        self
    }

    pub fn without_preview(mut self) -> Self {
        self.show_preview = false;
        self
    }

    pub fn with_preview_highlight(mut self) -> Self {
        self.highlight_query_in_preview = true;
        self
    }

    /// Replaces items directly (for live search-as-you-type where items are already filtered).
    pub fn set_raw_items(&mut self, items: Vec<PickerItem<T>>) {
        let q_lower = self.query.to_lowercase();
        self.filtered = items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let mut indices = Vec::new();
                if !q_lower.is_empty() {
                    let t_lower = item.title.to_lowercase();
                    if let Some(pos) = t_lower.find(&q_lower) {
                        let c_start = t_lower[..pos].chars().count();
                        let c_len = q_lower.chars().count();
                        for c in c_start..(c_start + c_len) {
                            indices.push(c);
                        }
                    }
                }
                (i, indices)
            })
            .collect();
        self.items = items;
        self.selected = 0;
        self.uploaded_previews.clear();
        self.last_placed_item = None;
    }

    pub fn refilter(&mut self) {
        let mut matches: Vec<(i32, usize, Vec<usize>)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                fuzzy::score_title_and_url(&self.query, &item.title, &item.subtitle)
                    .map(|(score, idx)| (score, i, idx))
            })
            .collect();
        if !self.query.is_empty() {
            matches.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        }
        self.filtered = matches.into_iter().map(|(_, i, idx)| (i, idx)).collect();
        if self.filtered.is_empty() {
            self.selected = 0;
        } else if self.selected >= self.filtered.len() {
            self.selected = self.filtered.len() - 1;
        }
    }

    pub fn push_char(&mut self, ch: char) {
        self.query.push(ch);
        self.selected = 0;
        self.refilter();
    }

    pub fn backspace(&mut self) {
        self.query.pop();
        self.selected = 0;
        self.refilter();
    }

    pub fn move_down(&mut self) {
        if !self.filtered.is_empty() {
            self.selected = (self.selected + 1) % self.filtered.len();
        }
    }

    pub fn move_up(&mut self) {
        if !self.filtered.is_empty() {
            self.selected = if self.selected == 0 {
                self.filtered.len() - 1
            } else {
                self.selected - 1
            };
        }
    }

    pub fn selected_item(&self) -> Option<&PickerItem<T>> {
        let &(orig_idx, _) = self.filtered.get(self.selected)?;
        self.items.get(orig_idx)
    }

    pub fn remove_selected(&mut self) -> Option<PickerItem<T>> {
        let &(orig_idx, _) = self.filtered.get(self.selected)?;
        let removed = self.items.remove(orig_idx);
        self.uploaded_previews.clear();
        self.last_placed_item = None;
        self.refilter();
        Some(removed)
    }

    pub fn remove_where<F: Fn(&PickerItem<T>) -> bool>(&mut self, pred: F) -> Vec<PickerItem<T>> {
        let mut removed = Vec::new();
        let mut kept = Vec::with_capacity(self.items.len());
        for item in self.items.drain(..) {
            if pred(&item) {
                removed.push(item);
            } else {
                kept.push(item);
            }
        }
        self.items = kept;
        self.uploaded_previews.clear();
        self.last_placed_item = None;
        self.refilter();
        removed
    }

    pub fn cleanup_previews(&mut self, out: &mut Vec<u8>) {
        for (_, id) in self.uploaded_previews.drain() {
            graphics::encode_delete_image(out, id);
        }
        self.last_placed_item = None;
    }

    pub fn invalidate_previews(&mut self) {
        self.uploaded_previews.clear();
        self.last_placed_item = None;
    }

    pub fn update_preview(&mut self, area: Rect, local_tx: &mut LocalTransfer, out: &mut Vec<u8>) {
        let Some(preview_box) = preview_inner_rect(area) else {
            return;
        };
        let Some(&(orig_idx, _)) = self.filtered.get(self.selected) else {
            return;
        };
        if self.last_placed_item == Some(orig_idx) {
            return;
        }
        let Some(ref thumb) = self.items[orig_idx].thumbnail else {
            return;
        };
        if thumb.width == 0 || thumb.height == 0 {
            return;
        }

        // Delete previous preview placement only (keep uploaded image cached).
        if let Some(prev_idx) = self.last_placed_item {
            if let Some(&prev_id) = self.uploaded_previews.get(&prev_idx) {
                out.extend_from_slice(
                    format!("\x1b_Ga=d,d=i,i={prev_id},p=1,q=2;\x1b\\").as_bytes(),
                );
            }
        }

        if let Some(&img_id) = self.uploaded_previews.get(&orig_idx) {
            out.extend_from_slice(
                format!("\x1b[{};{}H", preview_box.y + 1, preview_box.x + 1).as_bytes(),
            );
            out.extend_from_slice(
                format!(
                    "\x1b_Ga=p,i={img_id},p=1,c={},r={},q=2,C=1,z={PREVIEW_Z};\x1b\\",
                    preview_box.width, preview_box.height
                )
                .as_bytes(),
            );
        } else {
            let img_id = self.next_preview_id;
            self.next_preview_id += 1;
            graphics::encode_rgb_upload_and_place(
                out,
                &thumb.rgb,
                graphics::ImageSpec {
                    width: thumb.width,
                    height: thumb.height,
                    image_id: img_id,
                    placement_id: 1,
                },
                graphics::PlaceRect {
                    col: preview_box.x,
                    row: preview_box.y,
                    src_x: 0,
                    src_y: 0,
                    src_w: thumb.width,
                    src_h: thumb.height,
                    offset_x: 0,
                    offset_y: 0,
                    dst_cols: None,
                    dst_rows: None,
                    z: PREVIEW_Z,
                },
                local_tx,
            );
            self.uploaded_previews.insert(orig_idx, img_id);
        }
        self.last_placed_item = Some(orig_idx);
    }

    pub fn render(&self, frame: &mut Frame, area: Rect) {
        let modal = centered_modal(area);
        let bg = Color::Rgb(26, 30, 38);
        let border_style = Style::default().fg(Color::Rgb(100, 145, 220)).bg(bg);

        frame.render_widget(Clear, modal);

        let two_pane = self.show_preview && area.width >= 90;
        let panes = if two_pane {
            Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(48), Constraint::Percentage(52)])
                .split(modal)
        } else {
            Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(100)])
                .split(modal)
        };

        let title = format!(
            " {} ({}/{}) ",
            self.heading,
            self.filtered.len(),
            self.items.len()
        );
        let list_block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .style(Style::default().bg(bg).fg(Color::Rgb(220, 224, 232)))
            .border_style(border_style);
        let inner = list_block.inner(panes[0]);
        frame.render_widget(list_block, panes[0]);

        let list_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(2), Constraint::Min(1)])
            .split(inner);

        let query_line = Line::from(vec![
            Span::styled(" > ", Style::default().fg(Color::Rgb(110, 180, 255)).bg(bg)),
            Span::styled(self.query.clone(), Style::default().fg(Color::White).bg(bg)),
        ]);
        frame.render_widget(
            Paragraph::new(vec![
                query_line,
                Line::styled(
                    "─".repeat(inner.width as usize),
                    Style::default().fg(Color::Rgb(65, 72, 86)).bg(bg),
                ),
            ])
            .style(Style::default().bg(bg)),
            list_chunks[0],
        );

        let rows: Vec<ListItem> = self
            .filtered
            .iter()
            .enumerate()
            .map(|(vis_idx, &(orig_idx, ref match_idx))| {
                let item = &self.items[orig_idx];
                let is_sel = vis_idx == self.selected;
                let row_bg = if is_sel { Color::Rgb(48, 62, 88) } else { bg };
                let prefix = if is_sel { "> " } else { "  " };
                let star = if item.active_marker { "*" } else { " " };

                let mut spans = vec![Span::styled(
                    format!("{prefix}{star}"),
                    Style::default()
                        .fg(Color::Rgb(120, 190, 255))
                        .bg(row_bg)
                        .add_modifier(Modifier::BOLD),
                )];
                let clean_title = sanitize(&item.title);
                for (ci, ch) in clean_title.chars().enumerate() {
                    let st = if match_idx.contains(&ci) {
                        Style::default()
                            .fg(Color::Rgb(245, 200, 80))
                            .bg(row_bg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Color::White).bg(row_bg)
                    };
                    spans.push(Span::styled(ch.to_string(), st));
                }
                if self.show_subtitle_in_list {
                    let sub = Line::styled(
                        format!("   {}", sanitize(&item.subtitle)),
                        Style::default().fg(Color::Rgb(135, 145, 165)).bg(row_bg),
                    );
                    ListItem::new(vec![Line::from(spans), sub])
                } else {
                    ListItem::new(vec![Line::from(spans)])
                }
            })
            .collect();

        frame.render_widget(
            List::new(rows).style(Style::default().bg(bg)),
            list_chunks[1],
        );

        if two_pane {
            let preview_block = Block::default()
                .title(" Preview ")
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .style(Style::default().bg(bg))
                .border_style(border_style);
            let preview_inner = preview_block.inner(panes[1]);
            frame.render_widget(preview_block, panes[1]);
            if let Some(item) = self.selected_item() {
                if let Some(ref text) = item.preview_text {
                    let q_hl = if self.highlight_query_in_preview && !self.query.trim().is_empty() {
                        Some(self.query.trim())
                    } else {
                        None
                    };
                    let lines: Vec<Line<'static>> = text
                        .lines()
                        .enumerate()
                        .map(|(i, l)| {
                            let base_style = if l.starts_with("§ ") {
                                Style::default()
                                    .fg(Color::Rgb(120, 195, 245))
                                    .bg(bg)
                                    .add_modifier(Modifier::BOLD)
                            } else if q_hl.is_some() {
                                Style::default().fg(Color::Rgb(215, 220, 232)).bg(bg)
                            } else if i == 0 {
                                Style::default()
                                    .fg(Color::Rgb(240, 244, 252))
                                    .bg(bg)
                                    .add_modifier(Modifier::BOLD)
                            } else if l.starts_with("Target: ") || l.starts_with("Alt: ") {
                                Style::default().fg(Color::Rgb(125, 195, 250)).bg(bg)
                            } else {
                                Style::default().fg(Color::Rgb(205, 212, 224)).bg(bg)
                            };
                            let clean = sanitize(l);
                            if let Some(q) = q_hl.filter(|_| !l.starts_with("§ ")) {
                                highlight_line_spans(&clean, q, base_style)
                            } else {
                                Line::styled(clean, base_style)
                            }
                        })
                        .collect();
                    frame.render_widget(
                        Paragraph::new(lines)
                            .wrap(Wrap { trim: false })
                            .style(Style::default().bg(bg)),
                        preview_inner,
                    );
                }
            }
        }
    }
}

fn highlight_line_spans(line: &str, query: &str, base: Style) -> Line<'static> {
    let q_lower = query.to_lowercase();
    if q_lower.is_empty() {
        return Line::styled(line.to_string(), base);
    }
    let hl = Style::default()
        .fg(Color::Rgb(20, 20, 24))
        .bg(Color::Rgb(245, 205, 65))
        .add_modifier(Modifier::BOLD);
    let lower = line.to_lowercase();
    let chars: Vec<char> = line.chars().collect();
    let q_char_len = q_lower.chars().count();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut cur_char = 0usize;
    let mut search_from = 0usize;

    while let Some(rel) = lower[search_from..].find(&q_lower) {
        let byte_pos = search_from + rel;
        let match_char_start = lower[..byte_pos].chars().count();
        let match_char_end = (match_char_start + q_char_len).min(chars.len());
        if match_char_start > cur_char {
            let before: String = chars[cur_char..match_char_start].iter().collect();
            spans.push(Span::styled(before, base));
        }
        if match_char_end > match_char_start {
            let matched: String = chars[match_char_start..match_char_end].iter().collect();
            spans.push(Span::styled(matched, hl));
        }
        cur_char = match_char_end;
        search_from = (byte_pos + q_lower.len()).max(byte_pos + 1);
        while search_from < lower.len() && !lower.is_char_boundary(search_from) {
            search_from += 1;
        }
        if search_from >= lower.len() {
            break;
        }
    }
    if cur_char < chars.len() {
        let tail: String = chars[cur_char..].iter().collect();
        spans.push(Span::styled(tail, base));
    }
    if spans.is_empty() {
        Line::styled(line.to_string(), base)
    } else {
        Line::from(spans)
    }
}

pub fn centered_modal(area: Rect) -> Rect {
    let w = ((area.width as u32 * 82) / 100).clamp(36, area.width as u32) as u16;
    let h = ((area.height as u32 * 76) / 100).clamp(10, area.height as u32) as u16;
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    Rect::new(x, y, w, h)
}

pub fn preview_inner_rect(area: Rect) -> Option<Rect> {
    if area.width < 90 {
        return None;
    }
    let modal = centered_modal(area);
    let panes = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(48), Constraint::Percentage(52)])
        .split(modal);
    let p = panes[1];
    if p.width <= 2 || p.height <= 2 {
        return None;
    }
    Some(Rect::new(p.x + 1, p.y + 1, p.width - 2, p.height - 2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_navigates_deletes_and_collapses_when_narrow() {
        let items = vec![
            PickerItem {
                id: 1,
                title: "Rust docs".into(),
                subtitle: "https://doc.rust-lang.org".into(),
                active_marker: true,
                thumbnail: None,
                preview_text: None,
            },
            PickerItem {
                id: 2,
                title: "Kitty Graphics".into(),
                subtitle: "https://sw.kovidgoyal.net".into(),
                active_marker: false,
                thumbnail: None,
                preview_text: None,
            },
        ];
        let mut p = PickerState::new("Tabs", items);
        assert_eq!(p.filtered.len(), 2);
        p.push_char('k');
        p.push_char('i');
        assert_eq!(p.filtered.len(), 1);
        assert_eq!(p.selected_item().unwrap().id, 2);

        let removed = p.remove_selected().unwrap();
        assert_eq!(removed.id, 2);
        assert!(p.filtered.is_empty());

        // Narrow terminal collapses to 1 pane (no preview rect).
        assert!(preview_inner_rect(Rect::new(0, 0, 75, 24)).is_none());
        assert!(preview_inner_rect(Rect::new(0, 0, 110, 34)).is_some());
    }
}
