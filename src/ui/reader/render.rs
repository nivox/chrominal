use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};
use ratatui::Frame;

use super::jump::ReaderJumpDest;
use super::markdown::{InlineKind, LineKind, WrappedLine};
use super::{ReaderMode, ReaderState};
use crate::input::keymap::Keymap;
use crate::input::mode::SelectionMode;
use crate::ui::sanitize;

const BG: Color = Color::Reset;
const LINK_FG: Color = Color::Blue;
const SEARCH_BG: Color = Color::Rgb(245, 205, 65);
const SEARCH_ACTIVE_BG: Color = Color::Rgb(255, 150, 50);
const SELECT_FG: Color = Color::Black;
const SELECT_BG: Color = Color::Yellow;
const CARET_FG: Color = Color::Black;
const CARET_BG: Color = Color::Cyan;
const HINT_FG: Color = Color::Black;
const HINT_BG: Color = Color::Yellow;
const JUMP_PREFIX_FG: Color = Color::Rgb(255, 230, 120);
const JUMP_PREFIX_BG: Color = Color::Rgb(70, 58, 22);

pub fn render_reader(state: &mut ReaderState, frame: &mut Frame, area: Rect, keymap: &Keymap) {
    frame.render_widget(Clear, area);
    frame.render_widget(Block::default().style(Style::default().bg(BG)), area);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(area);

    render_header(state, frame, chunks[0]);
    let (vis_h, max_scroll) = render_body(state, frame, chunks[1]);
    render_footer(state, frame, chunks[2], vis_h, max_scroll, keymap);
}

fn render_header(state: &ReaderState, frame: &mut Frame, area: Rect) {
    let header_style = Style::default()
        .fg(Color::Rgb(220, 224, 232))
        .bg(Color::Rgb(30, 34, 42))
        .add_modifier(Modifier::BOLD);
    let (badge, badge_bg) = match &state.mode {
        ReaderMode::Normal => (" READER ", Color::Rgb(95, 195, 155)),
        ReaderMode::Caret(c) if c.selection_mode == SelectionMode::Char => {
            (" READER · VISUAL ", Color::Rgb(165, 65, 195))
        }
        ReaderMode::Caret(c) if c.selection_mode == SelectionMode::Line => {
            (" READER · V-LINE ", Color::Rgb(165, 65, 195))
        }
        ReaderMode::Caret(_) => (" READER · CARET ", Color::Rgb(45, 175, 195)),
        ReaderMode::Jump(_) => (" READER · JUMP ", Color::Rgb(220, 125, 40)),
    };
    let title = sanitize(&state.article.title);
    let header = Line::from(vec![
        Span::styled(
            badge,
            Style::default()
                .fg(Color::Black)
                .bg(badge_bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!(" {title}"), header_style),
    ]);
    frame.render_widget(Paragraph::new(header).style(header_style), area);
}

fn render_body(state: &mut ReaderState, frame: &mut Frame, area: Rect) -> (usize, usize) {
    let max_col_w = area
        .width
        .saturating_sub(4)
        .clamp(20, state.max_width.max(20));
    let pad_x = area.width.saturating_sub(max_col_w) / 2;
    let body_area = Rect::new(area.x + pad_x, area.y, max_col_w, area.height);
    state.ensure_wrapped(max_col_w);

    let vis_h = body_area.height as usize;
    if let Some(pos) = state.pending_sync.take() {
        state.apply_scroll_pos(&pos, vis_h);
    }
    let max_scroll = state.wrapped_lines.len().saturating_sub(vis_h.max(1));
    if state.scroll > max_scroll {
        state.scroll = max_scroll;
    }
    let end = (state.scroll + vis_h).min(state.wrapped_lines.len());
    let q_hl = state.search_query.trim().to_lowercase();

    let sel_range = match &state.mode {
        ReaderMode::Caret(c) => c.ordered_selection(&state.wrapped_lines),
        _ => None,
    };
    let caret_pos = match &state.mode {
        ReaderMode::Caret(c) => Some((c.line, c.col)),
        _ => None,
    };
    let pills = match &state.mode {
        ReaderMode::Jump(j) => j.pill_positions(),
        _ => Vec::new(),
    };
    let jump_match_spans = match &state.mode {
        ReaderMode::Jump(j) => j.matching_word_spans(),
        _ => Vec::new(),
    };
    let jump_active_query = match &state.mode {
        ReaderMode::Jump(j) => Some((j.dest, j.query.to_lowercase())),
        _ => None,
    };

    let styled_lines: Vec<Line<'static>> = state.wrapped_lines[state.scroll..end]
        .iter()
        .enumerate()
        .map(|(offset, wline)| {
            let line_idx = state.scroll + offset;
            let is_active_search = state.current_match_line == Some(line_idx);
            let line_pills: Vec<(usize, char)> = pills
                .iter()
                .filter(|&&(li, _, _)| li == line_idx)
                .map(|&(_, col, lbl)| (col, lbl))
                .collect();
            let line_jump_matches: Vec<(usize, usize, usize)> = jump_match_spans
                .iter()
                .filter(|&&(li, _, _, _)| li == line_idx)
                .map(|&(_, col, p_len, w_len)| (col, p_len, w_len))
                .collect();
            render_line(
                wline,
                line_idx,
                max_col_w,
                &q_hl,
                is_active_search,
                sel_range,
                caret_pos,
                &line_pills,
                &line_jump_matches,
                jump_active_query.as_ref().map(|(d, q)| (*d, q.as_str())),
            )
        })
        .collect();

    frame.render_widget(
        Paragraph::new(styled_lines).style(Style::default().bg(BG)),
        body_area,
    );
    (vis_h, max_scroll)
}

#[allow(clippy::too_many_arguments)]
fn render_line(
    wline: &WrappedLine,
    line_idx: usize,
    max_col_w: u16,
    q_hl: &str,
    is_active_search: bool,
    sel_range: Option<((usize, usize), (usize, usize))>,
    caret_pos: Option<(usize, usize)>,
    pills: &[(usize, char)],
    jump_matches: &[(usize, usize, usize)],
    jump_info: Option<(ReaderJumpDest, &str)>,
) -> Line<'static> {
    if wline.kind == LineKind::CodeFence {
        return Line::from(Span::styled(
            "─".repeat(max_col_w.min(48) as usize),
            Style::default().fg(Color::DarkGray),
        ));
    }

    let base_style = match wline.kind {
        LineKind::Code => Style::default().fg(Color::Green),
        LineKind::Heading(1) => Style::default()
            .fg(Color::Reset)
            .add_modifier(Modifier::BOLD),
        LineKind::Heading(_) => Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
        LineKind::Quote => Style::default()
            .fg(Color::DarkGray)
            .add_modifier(Modifier::ITALIC),
        _ => Style::default().fg(Color::Reset),
    };

    let mut chars: Vec<char> = wline.text.chars().collect();
    if chars.is_empty() {
        if caret_pos == Some((line_idx, 0)) {
            return Line::from(Span::styled(
                " ",
                Style::default()
                    .fg(CARET_FG)
                    .bg(CARET_BG)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        return Line::from("");
    }

    let mut styles = vec![base_style; chars.len()];

    // Layer 2: inline styles
    for is in &wline.inlines {
        let s = is.start_col.min(styles.len());
        let e = is.end_col.min(styles.len());
        for st in &mut styles[s..e] {
            match is.kind {
                InlineKind::Code => {
                    *st = st.fg(Color::Green);
                }
                InlineKind::Emphasis => *st = st.add_modifier(Modifier::ITALIC),
                InlineKind::Strong => *st = st.add_modifier(Modifier::BOLD),
            }
        }
    }

    // Layer 3: links
    let jump_link_all = matches!(jump_info, Some((ReaderJumpDest::Link { .. }, "")));
    for ls in &wline.links {
        let s = ls.start_col.min(styles.len());
        let e = ls.end_col.min(styles.len());
        for st in &mut styles[s..e] {
            if jump_link_all {
                *st = st
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::UNDERLINED | Modifier::BOLD);
            } else {
                *st = st.fg(LINK_FG).add_modifier(Modifier::UNDERLINED);
            }
        }
    }

    // Layer 4: search match highlights
    if !q_hl.is_empty() {
        let hl_bg = if is_active_search {
            SEARCH_ACTIVE_BG
        } else {
            SEARCH_BG
        };
        let lower = wline.text.to_lowercase();
        let q_len = q_hl.chars().count();
        let mut from = 0usize;
        while let Some(rel) = lower[from..].find(q_hl) {
            let byte_pos = from + rel;
            let cs = lower[..byte_pos].chars().count();
            let ce = (cs + q_len).min(styles.len());
            for st in &mut styles[cs..ce] {
                *st = Style::default()
                    .fg(SELECT_FG)
                    .bg(hl_bg)
                    .add_modifier(Modifier::BOLD);
            }
            from = (byte_pos + q_hl.len()).max(byte_pos + 1);
            while from < lower.len() && !lower.is_char_boundary(from) {
                from += 1;
            }
            if from >= lower.len() {
                break;
            }
        }
    }

    // Layer 5: selection range
    if let Some(((sl, sc), (el, ec))) = sel_range {
        if line_idx >= sl && line_idx <= el {
            let from = if line_idx == sl { sc } else { 0 }.min(styles.len());
            let to = if line_idx == el {
                ec.saturating_add(1)
            } else {
                styles.len()
            }
            .min(styles.len());
            for st in &mut styles[from..to] {
                *st = Style::default().fg(SELECT_FG).bg(SELECT_BG);
            }
        }
    }

    // Layer 5.5: type-as-you-go jump candidate prefix/word highlights
    for &(col, p_len, w_len) in jump_matches {
        let s = col.min(styles.len());
        let p_end = col.saturating_add(p_len).min(styles.len());
        let w_end = col.saturating_add(w_len).min(styles.len());
        for st in &mut styles[s..p_end] {
            *st = Style::default()
                .fg(JUMP_PREFIX_FG)
                .bg(JUMP_PREFIX_BG)
                .add_modifier(Modifier::BOLD);
        }
        for st in &mut styles[p_end..w_end] {
            *st = st.add_modifier(Modifier::UNDERLINED);
        }
    }

    // Layer 6: inline conflict-free jump hint pills (overlay in-place to preserve line width)
    for &(col, lbl) in pills {
        if col < chars.len() {
            chars[col] = lbl.to_ascii_uppercase();
            styles[col] = Style::default()
                .fg(HINT_FG)
                .bg(HINT_BG)
                .add_modifier(Modifier::BOLD);
        } else if col == chars.len() && chars.len() < max_col_w as usize {
            chars.push(lbl.to_ascii_uppercase());
            styles.push(
                Style::default()
                    .fg(HINT_FG)
                    .bg(HINT_BG)
                    .add_modifier(Modifier::BOLD),
            );
        }
    }

    // Layer 7: caret block cursor
    if let Some((cl, cc)) = caret_pos {
        if cl == line_idx {
            let idx = cc.min(styles.len().saturating_sub(1));
            if idx < styles.len() {
                styles[idx] = Style::default()
                    .fg(CARET_FG)
                    .bg(CARET_BG)
                    .add_modifier(Modifier::BOLD);
            }
        }
    }

    // Merge adjacent equal styles into Spans.
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let st = styles[i];
        let mut j = i + 1;
        while j < chars.len() && styles[j] == st {
            j += 1;
        }
        let s: String = chars[i..j].iter().collect();
        spans.push(Span::styled(s, st));
        i = j;
    }
    Line::from(spans)
}

fn render_footer(
    state: &ReaderState,
    frame: &mut Frame,
    area: Rect,
    vis_h: usize,
    max_scroll: usize,
    keymap: &Keymap,
) {
    let pct = if state.wrapped_lines.len() <= vis_h {
        100
    } else {
        ((state.scroll * 100) / max_scroll.max(1)).min(100)
    };
    let footer_text = match &state.mode {
        ReaderMode::Jump(j) => {
            let kind = match j.dest {
                ReaderJumpDest::Link { new_tab: true } => "link+tab",
                ReaderJumpDest::Link { new_tab: false } => "link",
                ReaderJumpDest::Caret {
                    selection: SelectionMode::Char,
                    ..
                } => "visual",
                ReaderJumpDest::Caret {
                    selection: SelectionMode::Line,
                    ..
                } => "v-line",
                ReaderJumpDest::Caret {
                    selection: SelectionMode::None,
                    ..
                } => "caret",
            };
            format!(" {kind}: {}_ | Esc cancel   {pct}%", sanitize(&j.query))
        }
        ReaderMode::Caret(c) => {
            let count = keymap.pending_display();
            let count_str = if count.is_empty() {
                String::new()
            } else {
                format!(" [{count}]")
            };
            if let Some(link) = c.link_at_caret(&state.wrapped_lines, &state.links) {
                format!(" -> {}{count_str}   {pct}%", sanitize(&link.url))
            } else if c.is_selecting() {
                let label = if c.selection_mode == SelectionMode::Line {
                    "V-LINE"
                } else {
                    "VISUAL"
                };
                format!(
                    " {label} | h/j/k/l w/b {{/}} | y yank | v/V switch | Esc caret{count_str}   {pct}%"
                )
            } else {
                format!(
                    " h/j/k/l w/b {{/}} | v/V visual | f jump | y yank | Enter open | Esc exit{count_str}   {pct}%"
                )
            }
        }
        ReaderMode::Normal => {
            let q_hl = state.search_query.trim();
            if !q_hl.is_empty() {
                format!(
                    " /{} | n/N next/prev | f/F links | c/C caret | v/V visual | j/k scroll | Tab HTML | q close   {pct}%",
                    sanitize(q_hl)
                )
            } else {
                format!(
                    " j/k scroll | f/F links | c/C caret | v/V visual | / search | Tab HTML | Ctrl-G $EDITOR | y yank | q close   {pct}%"
                )
            }
        }
    };
    frame.render_widget(
        Paragraph::new(footer_text).style(
            Style::default()
                .fg(Color::Rgb(180, 190, 205))
                .bg(Color::Rgb(24, 27, 34)),
        ),
        area,
    );
}
