use std::collections::HashMap;

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Wrap};
use ratatui::Frame;

use crate::tabs::CachedThumb;
use crate::term::graphics::{self, LocalTransfer};
use crate::ui::fuzzy;
use crate::ui::reader::markdown::render_markdown_lines;
use crate::ui::{highlight_line_spans, sanitize};

pub const PREVIEW_Z: i32 = -1;
const PREVIEW_IMAGE_ID_BASE: u32 = 900_000;

#[derive(Debug, Clone)]
pub struct PickerItem<T> {
    pub id: T,
    pub title: String,
    pub subtitle: String,
    pub aliases: Vec<String>,
    pub right_badge: Option<String>,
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
    pub scroll_offset: usize,
    pub show_subtitle_in_list: bool,
    pub show_preview: bool,
    pub highlight_query_in_preview: bool,
    pub markdown_preview: bool,
    pub first_token_filter: bool,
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
            scroll_offset: 0,
            show_subtitle_in_list: true,
            show_preview: true,
            highlight_query_in_preview: false,
            markdown_preview: false,
            first_token_filter: false,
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

    pub fn with_markdown_preview(mut self) -> Self {
        self.markdown_preview = true;
        self
    }

    pub fn with_first_token_filter(mut self) -> Self {
        self.first_token_filter = true;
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
        self.scroll_offset = 0;
        self.uploaded_previews.clear();
        self.last_placed_item = None;
    }

    pub fn refilter(&mut self) {
        let filter_query = if self.first_token_filter {
            let trimmed = self.query.trim_start();
            trimmed
                .split_once(char::is_whitespace)
                .map(|(head, _)| head)
                .unwrap_or(trimmed)
        } else {
            self.query.as_str()
        };
        let mut matcher = fuzzy::FuzzyMatcher::new();
        let mut matches: Vec<(i32, usize, Vec<usize>)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                let mut best =
                    matcher.score_title_and_url(filter_query, &item.title, &item.subtitle);
                if !filter_query.is_empty() {
                    if item.title.eq_ignore_ascii_case(filter_query) {
                        let idx = (0..item.title.chars().count()).collect();
                        best = Some((i32::MAX / 2, idx));
                    } else if item
                        .aliases
                        .iter()
                        .any(|a| a.eq_ignore_ascii_case(filter_query))
                    {
                        let idx = best.map(|(_, id)| id).unwrap_or_default();
                        best = Some((i32::MAX / 2 - 1, idx));
                    } else {
                        for alias in &item.aliases {
                            if let Some((score, _)) = matcher.match_text(filter_query, alias) {
                                if best.as_ref().is_none_or(|(bs, _)| score > *bs) {
                                    best = Some((score, Vec::new()));
                                }
                            }
                        }
                    }
                }
                best.map(|(score, idx)| (score, i, idx))
            })
            .collect();
        if !filter_query.is_empty() {
            matches.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        }
        self.filtered = matches.into_iter().map(|(_, i, idx)| (i, idx)).collect();
        if self.filtered.is_empty() {
            self.selected = 0;
            self.scroll_offset = 0;
        } else if self.selected >= self.filtered.len() {
            self.selected = self.filtered.len() - 1;
        }
        if self.selected < self.scroll_offset {
            self.scroll_offset = self.selected;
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

    fn visible_slice(&mut self, list_height: u16) -> (usize, usize) {
        let item_h = if self.show_subtitle_in_list { 2 } else { 1 };
        let visible = (list_height as usize / item_h).max(1);
        if self.filtered.is_empty() || self.filtered.len() <= visible {
            self.scroll_offset = 0;
        } else {
            if self.selected < self.scroll_offset {
                self.scroll_offset = self.selected;
            } else if self.selected >= self.scroll_offset + visible {
                self.scroll_offset = self.selected + 1 - visible;
            }
            self.scroll_offset = self
                .scroll_offset
                .min(self.filtered.len().saturating_sub(visible));
        }
        let start = self.scroll_offset;
        let end = (start + visible).min(self.filtered.len());
        (start, end)
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect) {
        let modal = centered_modal(area);
        let bg = Color::Rgb(26, 30, 38);
        let border_style = Style::default().fg(Color::Rgb(100, 145, 220)).bg(bg);

        frame.render_widget(Clear, modal);

        let two_pane = self.show_preview && area.width >= 90;
        let constraints = if two_pane {
            vec![Constraint::Percentage(48), Constraint::Percentage(52)]
        } else {
            vec![Constraint::Percentage(100)]
        };
        let panes = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(constraints)
            .split(modal);

        self.render_list_pane(frame, panes[0], bg, border_style);
        if two_pane {
            self.render_preview_pane(frame, panes[1], bg, border_style);
        }
    }

    fn render_list_pane(&mut self, frame: &mut Frame, area: Rect, bg: Color, border_style: Style) {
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
        let inner = list_block.inner(area);
        frame.render_widget(list_block, area);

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

        let list_width = list_chunks[1].width as usize;
        let (start, end) = self.visible_slice(list_chunks[1].height);
        let rows: Vec<ListItem> = self.filtered[start..end]
            .iter()
            .enumerate()
            .map(|(offset, &(orig_idx, ref match_idx))| {
                let vis_idx = start + offset;
                self.build_list_item(
                    &self.items[orig_idx],
                    vis_idx == self.selected,
                    match_idx,
                    list_width,
                    bg,
                )
            })
            .collect();

        frame.render_widget(
            List::new(rows).style(Style::default().bg(bg)),
            list_chunks[1],
        );
    }

    fn build_list_item(
        &self,
        item: &PickerItem<T>,
        is_sel: bool,
        match_idx: &[usize],
        list_width: usize,
        bg: Color,
    ) -> ListItem<'static> {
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
        if let Some(ref badge) = item.right_badge {
            if !badge.is_empty() {
                let clean_badge = sanitize(badge);
                let used = 3 + clean_title.chars().count();
                let badge_len = clean_badge.chars().count() + 1;
                if list_width > used + badge_len + 1 {
                    let pad = list_width - used - badge_len;
                    spans.push(Span::styled(" ".repeat(pad), Style::default().bg(row_bg)));
                    spans.push(Span::styled(
                        format!("{clean_badge} "),
                        Style::default().fg(Color::Rgb(135, 185, 235)).bg(row_bg),
                    ));
                }
            }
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
    }

    fn render_preview_pane(&self, frame: &mut Frame, area: Rect, bg: Color, border_style: Style) {
        let preview_block = Block::default()
            .title(" Preview ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .style(Style::default().bg(bg))
            .border_style(border_style);
        let preview_inner = preview_block.inner(area);
        frame.render_widget(preview_block, area);
        let Some(text) = self.selected_item().and_then(|i| i.preview_text.as_deref()) else {
            return;
        };
        if self.markdown_preview {
            let lines = render_markdown_lines(text, preview_inner.width, bg);
            frame.render_widget(
                Paragraph::new(lines).style(Style::default().bg(bg)),
                preview_inner,
            );
            return;
        }
        let q_hl = self
            .highlight_query_in_preview
            .then(|| self.query.trim())
            .filter(|q| !q.is_empty());
        let lines: Vec<Line<'static>> = text
            .lines()
            .enumerate()
            .map(|(i, l)| style_preview_line(i, l, q_hl, bg))
            .collect();
        frame.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .style(Style::default().bg(bg)),
            preview_inner,
        );
    }
}

fn style_preview_line(i: usize, line: &str, q_hl: Option<&str>, bg: Color) -> Line<'static> {
    let base_style = if line.starts_with("§ ") {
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
    } else if line.starts_with("Target: ") || line.starts_with("Alt: ") {
        Style::default().fg(Color::Rgb(125, 195, 250)).bg(bg)
    } else {
        Style::default().fg(Color::Rgb(205, 212, 224)).bg(bg)
    };
    let clean = sanitize(line);
    if let Some(q) = q_hl.filter(|_| !line.starts_with("§ ")) {
        let hl = Style::default()
            .fg(Color::Rgb(20, 20, 24))
            .bg(Color::Rgb(245, 205, 65))
            .add_modifier(Modifier::BOLD);
        highlight_line_spans(&clean, q, base_style, hl)
    } else {
        Line::styled(clean, base_style)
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
                aliases: Vec::new(),
                right_badge: None,
                active_marker: true,
                thumbnail: None,
                preview_text: None,
            },
            PickerItem {
                id: 2,
                title: "Kitty Graphics".into(),
                subtitle: "https://sw.kovidgoyal.net".into(),
                aliases: Vec::new(),
                right_badge: None,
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

    #[test]
    fn scrolls_list_to_keep_selection_visible() {
        let items: Vec<PickerItem<usize>> = (0..10)
            .map(|i| PickerItem {
                id: i,
                title: format!("Item {i}"),
                subtitle: format!("Sub {i}"),
                aliases: Vec::new(),
                right_badge: None,
                active_marker: false,
                thumbnail: None,
                preview_text: None,
            })
            .collect();
        let mut p = PickerState::new("Compact", items.clone()).with_compact_list();
        assert_eq!(p.visible_slice(3), (0, 3));
        p.move_down(); // 1
        assert_eq!(p.visible_slice(3), (0, 3));
        p.move_down(); // 2
        assert_eq!(p.visible_slice(3), (0, 3));
        p.move_down(); // 3 -> scroll down
        assert_eq!(p.visible_slice(3), (1, 4));
        p.move_up(); // 2 -> stays visible
        assert_eq!(p.visible_slice(3), (1, 4));
        p.move_up(); // 1 -> stays visible
        assert_eq!(p.visible_slice(3), (1, 4));
        p.move_up(); // 0 -> scroll up
        assert_eq!(p.visible_slice(3), (0, 3));
        p.move_up(); // wrap to 9
        assert_eq!(p.visible_slice(3), (7, 10));
        p.move_down(); // wrap to 0
        assert_eq!(p.visible_slice(3), (0, 3));

        // 2-line items with subtitles (height 5 fits 2 items)
        let mut p2 = PickerState::new("Subtitles", items);
        assert_eq!(p2.visible_slice(5), (0, 2));
        p2.selected = 4;
        assert_eq!(p2.visible_slice(5), (3, 5));
        p2.selected = 1;
        assert_eq!(p2.visible_slice(5), (1, 3));
    }
}
