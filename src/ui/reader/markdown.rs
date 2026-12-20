use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::ui::sanitize;

#[derive(Debug, Clone)]
pub struct ReaderLink {
    pub text: String,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkSpan {
    pub link_id: usize,
    pub start_col: usize,
    pub end_col: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineKind {
    Code,
    Emphasis,
    Strong,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineSpan {
    pub start_col: usize,
    pub end_col: usize,
    pub kind: InlineKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Normal,
    CodeFence,
    Code,
    Heading(u8),
    Quote,
    ListItem,
}

#[derive(Debug, Clone)]
pub struct WrappedLine {
    pub text: String,
    pub kind: LineKind,
    pub soft_wrapped: bool,
    pub links: Vec<LinkSpan>,
    pub inlines: Vec<InlineSpan>,
}

impl WrappedLine {
    pub fn blank() -> Self {
        Self {
            text: String::new(),
            kind: LineKind::Normal,
            soft_wrapped: false,
            links: Vec::new(),
            inlines: Vec::new(),
        }
    }

    pub fn char_len(&self) -> usize {
        self.text.chars().count()
    }
}

struct BlockBuf {
    text: String,
    char_len: usize,
    kind: LineKind,
    prefix: String,
    subsequent_indent: String,
    links: Vec<LinkSpan>,
    inlines: Vec<InlineSpan>,
}

impl BlockBuf {
    fn new(kind: LineKind, prefix: String, subsequent_indent: String) -> Self {
        Self {
            text: String::new(),
            char_len: 0,
            kind,
            prefix,
            subsequent_indent,
            links: Vec::new(),
            inlines: Vec::new(),
        }
    }

    fn push_str(&mut self, s: &str) {
        let clean = sanitize(s);
        self.char_len += clean.chars().count();
        self.text.push_str(&clean);
    }

    fn flush(self, max_w: usize, out: &mut Vec<WrappedLine>) {
        if self.text.trim().is_empty() {
            return;
        }
        let full = format!("{}{}", self.prefix, self.text);
        let prefix_chars = self.prefix.chars().count();
        let sub_chars = self.subsequent_indent.chars().count();
        let opts = textwrap::Options::new(max_w.max(1))
            .subsequent_indent(&self.subsequent_indent)
            .break_words(false)
            .word_separator(textwrap::WordSeparator::AsciiSpace)
            .word_splitter(textwrap::WordSplitter::NoHyphenation);

        let wrapped = textwrap::wrap(&full, opts);
        let mut cursor = 0usize; // char offset within `self.text` (without prefix/indent)
        for (line_idx, wline) in wrapped.into_iter().enumerate() {
            let line_str = wline.into_owned();
            let lead_chars = if line_idx == 0 {
                prefix_chars
            } else {
                sub_chars
            };
            let line_chars: Vec<char> = line_str.chars().collect();
            let body_len = line_chars.len().saturating_sub(lead_chars);

            // Advance cursor over any ASCII whitespace eaten by wrapping between lines.
            if line_idx > 0 {
                let text_chars: Vec<char> = self.text.chars().collect();
                while cursor < text_chars.len() && text_chars[cursor] == ' ' {
                    cursor += 1;
                }
            }
            let body_start = cursor;
            let body_end = body_start + body_len;

            let mut links = Vec::new();
            for ls in &self.links {
                let s = ls.start_col.max(body_start);
                let e = ls.end_col.min(body_end);
                if s < e {
                    links.push(LinkSpan {
                        link_id: ls.link_id,
                        start_col: lead_chars + (s - body_start),
                        end_col: lead_chars + (e - body_start),
                    });
                }
            }

            let mut inlines = Vec::new();
            for is in &self.inlines {
                let s = is.start_col.max(body_start);
                let e = is.end_col.min(body_end);
                if s < e {
                    inlines.push(InlineSpan {
                        start_col: lead_chars + (s - body_start),
                        end_col: lead_chars + (e - body_start),
                        kind: is.kind,
                    });
                }
            }

            out.push(WrappedLine {
                text: line_str,
                kind: self.kind,
                soft_wrapped: line_idx > 0,
                links,
                inlines,
            });
            cursor = body_end;
        }
    }
}

fn push_blank_if_needed(out: &mut Vec<WrappedLine>) {
    if out.last().is_some_and(|l| !l.text.is_empty()) {
        out.push(WrappedLine::blank());
    }
}

fn heading_level_num(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// Parse Markdown with `pulldown-cmark` and wrap to `max_w` terminal columns,
/// returning clean display lines (without raw `[text](url)` syntax) and a table
/// of extracted links with char-indexed spans.
pub fn parse_and_wrap_markdown(md: &str, max_w: usize) -> (Vec<WrappedLine>, Vec<ReaderLink>) {
    let opts = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES;
    let parser = Parser::new_ext(md, opts);

    let mut out: Vec<WrappedLine> = Vec::new();
    let mut links: Vec<ReaderLink> = Vec::new();
    let mut current: Option<BlockBuf> = None;

    let mut in_code_block = false;
    let mut code_buf = String::new();
    let mut in_blockquote = false;
    let mut list_stack: Vec<Option<u64>> = Vec::new();

    // Active inline state
    let mut active_link: Option<(usize, String, usize)> = None; // (id, url, start_col)
    let mut active_em: Option<usize> = None;
    let mut active_strong: Option<usize> = None;

    let finish_block = |cur: &mut Option<BlockBuf>, out: &mut Vec<WrappedLine>| {
        if let Some(b) = cur.take() {
            b.flush(max_w, out);
        }
    };

    for event in parser {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                finish_block(&mut current, &mut out);
                push_blank_if_needed(&mut out);
                let lvl = heading_level_num(level);
                current = Some(BlockBuf::new(
                    LineKind::Heading(lvl),
                    format!("{} ", "#".repeat(lvl as usize)),
                    String::new(),
                ));
            }
            Event::End(TagEnd::Heading(_)) => {
                finish_block(&mut current, &mut out);
                push_blank_if_needed(&mut out);
            }
            Event::Start(Tag::Paragraph) => {
                if current.is_none() {
                    let (kind, prefix, sub) = if in_blockquote {
                        (LineKind::Quote, "> ".to_string(), "> ".to_string())
                    } else {
                        (LineKind::Normal, String::new(), String::new())
                    };
                    current = Some(BlockBuf::new(kind, prefix, sub));
                }
            }
            Event::End(TagEnd::Paragraph) => {
                if list_stack.is_empty() {
                    finish_block(&mut current, &mut out);
                    push_blank_if_needed(&mut out);
                }
            }
            Event::Start(Tag::BlockQuote(_)) => {
                finish_block(&mut current, &mut out);
                in_blockquote = true;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                finish_block(&mut current, &mut out);
                in_blockquote = false;
                push_blank_if_needed(&mut out);
            }
            Event::Start(Tag::List(first_num)) => {
                finish_block(&mut current, &mut out);
                list_stack.push(first_num);
            }
            Event::End(TagEnd::List(_)) => {
                finish_block(&mut current, &mut out);
                list_stack.pop();
                if list_stack.is_empty() {
                    push_blank_if_needed(&mut out);
                }
            }
            Event::Start(Tag::Item) => {
                finish_block(&mut current, &mut out);
                let prefix = match list_stack.last_mut() {
                    Some(Some(n)) => {
                        let p = format!("{n}. ");
                        *n += 1;
                        p
                    }
                    _ => "- ".to_string(),
                };
                let sub = " ".repeat(prefix.chars().count());
                current = Some(BlockBuf::new(LineKind::ListItem, prefix, sub));
            }
            Event::End(TagEnd::Item) => {
                finish_block(&mut current, &mut out);
            }
            Event::Start(Tag::CodeBlock(_)) => {
                finish_block(&mut current, &mut out);
                push_blank_if_needed(&mut out);
                in_code_block = true;
                code_buf.clear();
                out.push(WrappedLine {
                    text: "```".to_string(),
                    kind: LineKind::CodeFence,
                    soft_wrapped: false,
                    links: Vec::new(),
                    inlines: Vec::new(),
                });
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code_block = false;
                let trimmed = code_buf.trim_end_matches('\n');
                if !trimmed.is_empty() {
                    for line in trimmed.split('\n') {
                        out.push(WrappedLine {
                            text: sanitize(line),
                            kind: LineKind::Code,
                            soft_wrapped: false,
                            links: Vec::new(),
                            inlines: Vec::new(),
                        });
                    }
                }
                code_buf.clear();
                out.push(WrappedLine {
                    text: "```".to_string(),
                    kind: LineKind::CodeFence,
                    soft_wrapped: false,
                    links: Vec::new(),
                    inlines: Vec::new(),
                });
                push_blank_if_needed(&mut out);
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                let b = current.get_or_insert_with(|| {
                    BlockBuf::new(LineKind::Normal, String::new(), String::new())
                });
                let id = links.len();
                active_link = Some((id, dest_url.to_string(), b.char_len));
            }
            Event::End(TagEnd::Link) => {
                if let (Some((id, url, start_col)), Some(b)) =
                    (active_link.take(), current.as_mut())
                {
                    let end_col = b.char_len;
                    if start_col < end_col && !url.is_empty() {
                        let text: String = b
                            .text
                            .chars()
                            .skip(start_col)
                            .take(end_col - start_col)
                            .collect();
                        links.push(ReaderLink { text, url });
                        b.links.push(LinkSpan {
                            link_id: id,
                            start_col,
                            end_col,
                        });
                    }
                }
            }
            Event::Start(Tag::Emphasis) => {
                if let Some(b) = current.as_ref() {
                    active_em = Some(b.char_len);
                }
            }
            Event::End(TagEnd::Emphasis) => {
                if let (Some(start_col), Some(b)) = (active_em.take(), current.as_mut()) {
                    if start_col < b.char_len {
                        b.inlines.push(InlineSpan {
                            start_col,
                            end_col: b.char_len,
                            kind: InlineKind::Emphasis,
                        });
                    }
                }
            }
            Event::Start(Tag::Strong) => {
                if let Some(b) = current.as_ref() {
                    active_strong = Some(b.char_len);
                }
            }
            Event::End(TagEnd::Strong) => {
                if let (Some(start_col), Some(b)) = (active_strong.take(), current.as_mut()) {
                    if start_col < b.char_len {
                        b.inlines.push(InlineSpan {
                            start_col,
                            end_col: b.char_len,
                            kind: InlineKind::Strong,
                        });
                    }
                }
            }
            Event::Code(s) => {
                if in_code_block {
                    code_buf.push_str(&s);
                } else {
                    let b = current.get_or_insert_with(|| {
                        BlockBuf::new(LineKind::Normal, String::new(), String::new())
                    });
                    let start_col = b.char_len;
                    b.push_str(&s);
                    if start_col < b.char_len {
                        b.inlines.push(InlineSpan {
                            start_col,
                            end_col: b.char_len,
                            kind: InlineKind::Code,
                        });
                    }
                }
            }
            Event::Text(s) => {
                if in_code_block {
                    code_buf.push_str(&s);
                } else {
                    let b = current.get_or_insert_with(|| {
                        BlockBuf::new(LineKind::Normal, String::new(), String::new())
                    });
                    b.push_str(&s);
                }
            }
            Event::SoftBreak => {
                if in_code_block {
                    code_buf.push('\n');
                } else if let Some(b) = current.as_mut() {
                    b.push_str(" ");
                }
            }
            Event::HardBreak => {
                if in_code_block {
                    code_buf.push('\n');
                } else {
                    finish_block(&mut current, &mut out);
                }
            }
            Event::Rule => {
                finish_block(&mut current, &mut out);
                push_blank_if_needed(&mut out);
                out.push(WrappedLine {
                    text: "─".repeat(max_w.min(48)),
                    kind: LineKind::CodeFence,
                    soft_wrapped: false,
                    links: Vec::new(),
                    inlines: Vec::new(),
                });
                push_blank_if_needed(&mut out);
            }
            _ => {}
        }
    }
    finish_block(&mut current, &mut out);
    while out.last().is_some_and(|l| l.text.is_empty()) {
        out.pop();
    }
    (out, links)
}

pub fn render_markdown_lines(md: &str, max_w: u16, bg: Color) -> Vec<Line<'static>> {
    let (wrapped, _) = parse_and_wrap_markdown(md, max_w.max(1) as usize);
    wrapped
        .into_iter()
        .map(|wline| {
            if wline.kind == LineKind::CodeFence {
                return Line::from(Span::styled(
                    "─".repeat(max_w.min(48) as usize),
                    Style::default().fg(Color::Rgb(80, 90, 110)).bg(bg),
                ));
            }
            let base_style = match wline.kind {
                LineKind::Heading(1) => Style::default()
                    .fg(Color::Rgb(240, 244, 252))
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
                LineKind::Heading(_) => Style::default()
                    .fg(Color::Rgb(120, 195, 245))
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
                LineKind::Code => Style::default().fg(Color::Rgb(135, 215, 145)).bg(bg),
                LineKind::Quote => Style::default()
                    .fg(Color::Rgb(155, 165, 185))
                    .bg(bg)
                    .add_modifier(Modifier::ITALIC),
                _ => Style::default().fg(Color::Rgb(205, 212, 224)).bg(bg),
            };
            let chars: Vec<char> = wline.text.chars().collect();
            if chars.is_empty() {
                return Line::styled("", Style::default().bg(bg));
            }
            let mut styles = vec![base_style; chars.len()];
            for is in &wline.inlines {
                let s = is.start_col.min(styles.len());
                let e = is.end_col.min(styles.len());
                for st in &mut styles[s..e] {
                    match is.kind {
                        InlineKind::Code => {
                            *st = st.fg(Color::Rgb(135, 215, 145));
                        }
                        InlineKind::Emphasis => *st = st.add_modifier(Modifier::ITALIC),
                        InlineKind::Strong => {
                            *st = st
                                .fg(Color::Rgb(235, 240, 248))
                                .add_modifier(Modifier::BOLD);
                        }
                    }
                }
            }
            let mut spans: Vec<Span<'static>> = Vec::new();
            let mut start = 0usize;
            for i in 1..=chars.len() {
                if i == chars.len() || styles[i] != styles[start] {
                    let chunk: String = chars[start..i].iter().collect();
                    spans.push(Span::styled(chunk, styles[start]));
                    start = i;
                }
            }
            Line::from(spans)
        })
        .collect()
}

#[cfg(test)]
pub fn wrap_markdown(md: &str, max_w: usize) -> Vec<String> {
    let (lines, _) = parse_and_wrap_markdown(md, max_w);
    lines.into_iter().map(|l| l.text).collect()
}
