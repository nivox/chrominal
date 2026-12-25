pub mod caret;
mod extract;
pub mod jump;
pub mod markdown;
mod render;

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::process::Command;

use ratatui::layout::Rect;
use ratatui::Frame;
use serde_json::Value;

pub use caret::ReaderCaret;
pub use extract::{
    reader_extract_js, reader_overlay_mount_js, reader_overlay_remove_js, sync_page_scroll_js,
};
pub use jump::{ReaderJumpDest, ReaderJumpOutcome, ReaderJumpState};
#[cfg(test)]
pub use markdown::wrap_markdown;
pub use markdown::{parse_and_wrap_markdown, LineKind, ReaderLink, WrappedLine};

#[derive(Debug, Clone, Default)]
pub struct ReaderScrollPos {
    pub anchor: String,
    pub ratio: f64,
}

impl ReaderScrollPos {
    pub fn from_json(raw: &str) -> Self {
        let Ok(v) = serde_json::from_str::<Value>(raw) else {
            return Self::default();
        };
        Self::from_value(&v)
    }

    fn from_value(v: &Value) -> Self {
        let anchor = v
            .get("anchor")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        let ratio = v
            .get("ratio")
            .and_then(|n| n.as_f64())
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);
        Self { anchor, ratio }
    }
}

#[derive(Debug, Clone)]
pub struct ExtractedArticle {
    pub title: String,
    pub url: String,
    pub byline: String,
    pub markdown: String,
    pub html: String,
    pub scroll_pos: ReaderScrollPos,
}

impl ExtractedArticle {
    pub fn from_json(raw: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(raw).ok()?;
        let markdown = v.get("markdown")?.as_str()?.to_string();
        if markdown.trim().is_empty() {
            return None;
        }
        let scroll_pos = v
            .get("scrollPos")
            .map(ReaderScrollPos::from_value)
            .unwrap_or_default();
        Some(Self {
            title: v
                .get("title")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string(),
            url: v
                .get("url")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string(),
            byline: v
                .get("byline")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string(),
            markdown,
            html: v
                .get("html")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string(),
            scroll_pos,
        })
    }
}

#[derive(Debug, Clone)]
pub struct ReaderSearchMatch {
    pub line_idx: usize,
    pub word: String,
    pub pct: u8,
    pub heading: String,
    pub para: String,
    pub count: usize,
}

#[derive(Debug, Clone)]
pub enum ReaderMode {
    Normal,
    Caret(ReaderCaret),
    Jump(ReaderJumpState),
}

#[derive(Debug, Clone)]
pub struct ReaderState {
    pub article: ExtractedArticle,
    pub scroll: usize,
    pub search_query: String,
    pub current_match_line: Option<usize>,
    pub last_rendered_width: u16,
    pub max_width: u16,
    pub mode: ReaderMode,
    pub saved_caret: Option<ReaderCaret>,
    pub(crate) pending_sync: Option<ReaderScrollPos>,
    pub wrapped_lines: Vec<WrappedLine>,
    pub links: Vec<ReaderLink>,
}

impl ReaderState {
    pub fn new(article: ExtractedArticle) -> Self {
        Self {
            article,
            scroll: 0,
            search_query: String::new(),
            current_match_line: None,
            last_rendered_width: 0,
            max_width: 88,
            mode: ReaderMode::Normal,
            saved_caret: None,
            pending_sync: None,
            wrapped_lines: Vec::new(),
            links: Vec::new(),
        }
    }

    pub fn new_at(article: ExtractedArticle, pos: ReaderScrollPos) -> Self {
        let mut s = Self::new(article);
        s.pending_sync = Some(pos);
        s
    }

    pub fn with_max_width(mut self, max_width: u16) -> Self {
        self.max_width = max_width.max(20);
        self
    }

    pub fn ensure_wrapped(&mut self, content_w: u16) {
        if self.last_rendered_width == content_w && !self.wrapped_lines.is_empty() {
            return;
        }
        self.last_rendered_width = content_w;
        let (lines, links) =
            parse_and_wrap_markdown(&self.article.markdown, content_w.max(20) as usize);
        self.wrapped_lines = lines;
        self.links = links;
        if let ReaderMode::Caret(ref mut c) = self.mode {
            c.clamp_to_lines(&self.wrapped_lines);
        }
    }

    pub fn ensure_wrapped_default(&mut self, cols: u16) {
        if self.wrapped_lines.is_empty() {
            let w = cols.saturating_sub(4).clamp(20, self.max_width.max(20));
            self.ensure_wrapped(w);
        }
    }

    pub fn start_jump(&mut self, dest: ReaderJumpDest, vis_h: usize, return_to_caret: bool) {
        if return_to_caret {
            if let ReaderMode::Caret(c) = std::mem::replace(&mut self.mode, ReaderMode::Normal) {
                self.saved_caret = Some(c);
            }
        } else {
            self.saved_caret = None;
        }
        let j = ReaderJumpState::start(
            dest,
            return_to_caret,
            &self.wrapped_lines,
            &self.links,
            self.scroll,
            vis_h,
        );
        self.mode = ReaderMode::Jump(j);
    }

    pub fn enter_caret_at_viewport(&mut self, vis_h: usize) {
        let end = (self.scroll + vis_h).min(self.wrapped_lines.len());
        let line = (self.scroll..end)
            .find(|&i| !self.wrapped_lines[i].text.trim().is_empty())
            .unwrap_or(self.scroll);
        self.mode = ReaderMode::Caret(ReaderCaret::new(line, 0));
    }

    pub fn restore_after_jump(&mut self, return_to_caret: bool) {
        if return_to_caret {
            if let Some(c) = self.saved_caret.take() {
                self.mode = ReaderMode::Caret(c);
                return;
            }
        }
        self.saved_caret = None;
        self.mode = ReaderMode::Normal;
    }

    pub fn capture_position(&self, page_h: usize) -> ReaderScrollPos {
        if self.wrapped_lines.is_empty() || self.scroll == 0 {
            return ReaderScrollPos::default();
        }
        let max_scroll = self.wrapped_lines.len().saturating_sub(page_h.max(1));
        let ratio = if max_scroll > 0 {
            (self.scroll as f64 / max_scroll as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let anchor = extract_viewport_anchor(&self.wrapped_lines, self.scroll);
        ReaderScrollPos { anchor, ratio }
    }

    pub fn apply_scroll_pos(&mut self, pos: &ReaderScrollPos, vis_h: usize) {
        if self.wrapped_lines.is_empty() {
            return;
        }
        let max_scroll = self.wrapped_lines.len().saturating_sub(vis_h.max(1));
        let needle = normalize_ws(&pos.anchor).to_lowercase();
        if needle.chars().count() < 4 && pos.ratio <= 0.001 {
            self.scroll = 0;
            return;
        }
        if needle.chars().count() >= 4 {
            if let Some(line_idx) = find_anchor_line(&self.wrapped_lines, &needle, pos.ratio) {
                self.scroll = line_idx.min(max_scroll);
                return;
            }
        }
        self.scroll = ((max_scroll as f64) * pos.ratio.clamp(0.0, 1.0))
            .round()
            .min(max_scroll as f64) as usize;
    }

    pub fn clear_search(&mut self) {
        self.search_query.clear();
        self.current_match_line = None;
    }

    pub fn scroll_by(&mut self, delta: isize, page_h: usize) {
        let max_scroll = self.wrapped_lines.len().saturating_sub(page_h.max(1));
        if delta < 0 {
            self.scroll = self.scroll.saturating_sub(delta.unsigned_abs());
        } else {
            self.scroll = self.scroll.saturating_add(delta as usize).min(max_scroll);
        }
    }

    pub fn scroll_top(&mut self) {
        self.scroll = 0;
    }

    pub fn scroll_bottom(&mut self, page_h: usize) {
        self.scroll = self.wrapped_lines.len().saturating_sub(page_h.max(1));
    }

    pub fn jump_to_line(&mut self, line_idx: usize, page_h: usize) {
        if self.wrapped_lines.is_empty() {
            return;
        }
        let target = line_idx.min(self.wrapped_lines.len().saturating_sub(1));
        self.current_match_line = Some(target);
        let max_scroll = self.wrapped_lines.len().saturating_sub(page_h.max(1));
        self.scroll = target.saturating_sub(page_h / 3).min(max_scroll);
    }

    pub fn jump_search(&mut self, backward: bool, page_h: usize) -> bool {
        let q = self.search_query.trim().to_lowercase();
        if q.is_empty() || self.wrapped_lines.is_empty() {
            return false;
        }
        let n = self.wrapped_lines.len();
        let base = self.current_match_line.unwrap_or(self.scroll).min(n - 1);
        for step in 1..=n {
            let idx = if backward {
                (base + n - step) % n
            } else {
                (base + step) % n
            };
            if self.wrapped_lines[idx].text.to_lowercase().contains(&q) {
                self.jump_to_line(idx, page_h);
                return true;
            }
        }
        false
    }

    pub fn search_matches(&mut self, query: &str) -> Vec<ReaderSearchMatch> {
        let q_lower = query.trim().to_lowercase();
        if q_lower.is_empty() {
            return Vec::new();
        }
        if self.wrapped_lines.is_empty() {
            let w = self.last_rendered_width.max(20);
            self.ensure_wrapped(if self.last_rendered_width >= 20 {
                w
            } else {
                80
            });
        }
        let total = self.wrapped_lines.len().max(1);
        let mut out = Vec::new();
        let mut current_heading = String::new();
        let mut buf: Vec<(usize, &str)> = Vec::new();

        for (idx, wline) in self.wrapped_lines.iter().enumerate() {
            if out.len() >= 200 {
                break;
            }
            if wline.kind == LineKind::CodeFence {
                flush_reader_para(&mut buf, &q_lower, &current_heading, total, &mut out);
                continue;
            }
            let trimmed = wline.text.trim();
            if trimmed.is_empty() {
                flush_reader_para(&mut buf, &q_lower, &current_heading, total, &mut out);
                continue;
            }
            if let LineKind::Heading(lvl) = wline.kind {
                flush_reader_para(&mut buf, &q_lower, &current_heading, total, &mut out);
                let htext = strip_md_block_prefix(trimmed);
                if !htext.is_empty() {
                    current_heading =
                        format!("H{lvl}  {}", htext.chars().take(90).collect::<String>());
                }
                buf.push((idx, trimmed));
                flush_reader_para(&mut buf, &q_lower, &current_heading, total, &mut out);
                continue;
            }
            if wline.kind == LineKind::ListItem && !wline.soft_wrapped && !buf.is_empty() {
                flush_reader_para(&mut buf, &q_lower, &current_heading, total, &mut out);
            }
            buf.push((idx, trimmed));
        }
        flush_reader_para(&mut buf, &q_lower, &current_heading, total, &mut out);
        out.truncate(200);
        out
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, keymap: &crate::input::keymap::Keymap) {
        render::render_reader(self, frame, area, keymap);
    }

    pub fn open_in_editor(&self, editor_override: Option<&str>) -> Result<(), String> {
        edit_in_external_editor(&self.article.markdown, "md", editor_override).map(|_| ())
    }
}

pub fn edit_in_external_editor(
    initial: &str,
    ext: &str,
    editor_override: Option<&str>,
) -> Result<String, String> {
    let editor = editor_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| env::var("VISUAL").ok().filter(|s| !s.trim().is_empty()))
        .or_else(|| env::var("EDITOR").ok().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| "vi".to_string());
    let mut parts = editor.split_whitespace();
    let bin = parts
        .next()
        .ok_or_else(|| "empty $EDITOR value".to_string())?;
    let extra_args: Vec<&str> = parts.collect();

    let path = env::temp_dir().join(format!("chrominal-edit-{}.{ext}", std::process::id()));
    let _ = fs::remove_file(&path);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| format!("failed to create editor temp file: {e}"))?;
    f.write_all(initial.as_bytes())
        .map_err(|e| format!("failed to write editor temp file: {e}"))?;
    drop(f);

    let status = Command::new(bin)
        .args(extra_args)
        .arg(&path)
        .status()
        .map_err(|e| format!("failed to launch {bin}: {e}"));
    let result = match status {
        Ok(s) if s.success() => {
            fs::read_to_string(&path).map_err(|e| format!("failed to read editor temp file: {e}"))
        }
        Ok(s) => Err(format!("{bin} exited with {s}")),
        Err(e) => Err(e),
    };
    let _ = fs::remove_file(&path);
    result
}

fn is_word_delim(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | '"' | '\''
        )
}

fn count_occurrences(haystack: &str, needle: &str, start: usize) -> usize {
    let mut count = 0usize;
    let mut scan = start;
    while scan < haystack.len() {
        let Some(rel) = haystack[scan..].find(needle) else {
            break;
        };
        count += 1;
        scan = (scan + rel + needle.len()).max(scan + rel + 1);
        while scan < haystack.len() && !haystack.is_char_boundary(scan) {
            scan += 1;
        }
    }
    count
}

fn extract_word_and_preview(
    joined: String,
    match_char_start: usize,
    q_char_len: usize,
    fallback: &str,
) -> (String, String) {
    let chars: Vec<char> = joined.chars().collect();
    let start = match_char_start.min(chars.len());
    let end = (start + q_char_len).min(chars.len());
    let mut ws = start;
    while ws > 0 && !is_word_delim(chars[ws - 1]) {
        ws -= 1;
    }
    let mut we = end;
    while we < chars.len() && !is_word_delim(chars[we]) {
        we += 1;
    }
    let raw_word: String = chars[ws..we].iter().collect();
    let trimmed_word = raw_word.trim();
    let word: String = if trimmed_word.is_empty() {
        fallback.chars().take(60).collect()
    } else {
        trimmed_word.chars().take(60).collect()
    };

    let para = if chars.len() > 520 {
        let p_start = start.saturating_sub(140);
        let p_end = (p_start + 520).min(chars.len());
        let slice: String = chars[p_start..p_end].iter().collect();
        let prefix = if p_start > 0 { "…" } else { "" };
        let suffix = if p_end < chars.len() { "…" } else { "" };
        format!("{prefix}{slice}{suffix}")
    } else {
        joined
    };
    (word, para)
}

fn flush_reader_para(
    buf: &mut Vec<(usize, &str)>,
    q_lower: &str,
    heading: &str,
    total_lines: usize,
    out: &mut Vec<ReaderSearchMatch>,
) {
    if buf.is_empty() || out.len() >= 200 {
        buf.clear();
        return;
    }
    let mut joined = String::new();
    let mut line_starts: Vec<(usize, usize)> = Vec::with_capacity(buf.len());
    let mut char_len = 0usize;
    for &(idx, text) in buf.iter() {
        if !joined.is_empty() {
            joined.push(' ');
            char_len += 1;
        }
        line_starts.push((char_len, idx));
        joined.push_str(text);
        char_len += text.chars().count();
    }
    buf.clear();

    let lower = joined.to_lowercase();
    let Some(first_byte) = lower.find(q_lower) else {
        return;
    };
    let count = count_occurrences(&lower, q_lower, first_byte);
    let match_char_start = lower[..first_byte].chars().count();
    let line_idx = line_starts
        .iter()
        .rev()
        .find(|&&(c_start, _)| c_start <= match_char_start)
        .map(|&(_, idx)| idx)
        .unwrap_or(0);
    let (word, para) =
        extract_word_and_preview(joined, match_char_start, q_lower.chars().count(), q_lower);
    let pct = ((line_idx * 100) / total_lines.max(1)).min(100) as u8;
    out.push(ReaderSearchMatch {
        line_idx,
        word,
        pct,
        heading: heading.to_string(),
        para,
        count,
    });
}

fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_md_block_prefix(s: &str) -> &str {
    let s = s.trim();
    let hashes = s.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && s.as_bytes().get(hashes) == Some(&b' ') {
        return &s[hashes + 1..];
    }
    if let Some(rest) = s
        .strip_prefix("> ")
        .or_else(|| s.strip_prefix("- "))
        .or_else(|| s.strip_prefix("* "))
    {
        return rest;
    }
    let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 {
        if let Some(rest) = s[digits..].strip_prefix(". ") {
            return rest;
        }
    }
    s
}

fn is_anchor_skip_line(wline: &WrappedLine) -> bool {
    let trimmed = wline.text.trim();
    trimmed.is_empty()
        || wline.kind == LineKind::CodeFence
        || trimmed.starts_with("> Source:")
        || trimmed.starts_with("> Author:")
}

fn flush_anchor_block(parts: &mut Vec<&str>, fallback: &mut String) -> Option<String> {
    if parts.is_empty() {
        return None;
    }
    let text: String = normalize_ws(&parts.join(" ")).chars().take(100).collect();
    parts.clear();
    if text.chars().count() >= 20 {
        return Some(text);
    }
    if fallback.is_empty() && text.chars().count() >= 8 {
        *fallback = text;
    }
    None
}

fn extract_viewport_anchor(wrapped_lines: &[WrappedLine], scroll: usize) -> String {
    let start = scroll.min(wrapped_lines.len());
    let scan_end = (start + 12).min(wrapped_lines.len());
    let mut fallback = String::new();
    let mut raw_parts: Vec<&str> = Vec::new();

    for wline in &wrapped_lines[start..scan_end] {
        if is_anchor_skip_line(wline) {
            if let Some(good) = flush_anchor_block(&mut raw_parts, &mut fallback) {
                return good;
            }
            continue;
        }
        let starts_new_block = matches!(wline.kind, LineKind::Heading(_))
            || (wline.kind == LineKind::ListItem && !wline.soft_wrapped);
        if starts_new_block && !raw_parts.is_empty() {
            if let Some(good) = flush_anchor_block(&mut raw_parts, &mut fallback) {
                return good;
            }
        }
        raw_parts.push(strip_md_block_prefix(wline.text.trim()));
        if raw_parts.len() >= 3 {
            if let Some(good) = flush_anchor_block(&mut raw_parts, &mut fallback) {
                return good;
            }
        }
    }
    flush_anchor_block(&mut raw_parts, &mut fallback).unwrap_or(fallback)
}

fn score_anchor_para(
    lower: &str,
    anchor: &str,
    probe_full: &str,
    probe_short: &str,
    probe_mid: &str,
) -> Option<(u8, usize)> {
    if anchor.chars().count() < 16 {
        if lower == anchor {
            return Some((3, 0));
        }
        return lower.find(anchor).map(|b| (1, b));
    }
    if let Some(b) = lower.find(probe_full) {
        return Some((3, b));
    }
    if probe_short.chars().count() >= 12 {
        if let Some(b) = lower.find(probe_short) {
            return Some((2, b));
        }
    }
    if probe_mid.chars().count() >= 12 {
        if let Some(b) = lower.find(probe_mid) {
            return Some((1, b));
        }
    }
    None
}

fn find_anchor_line(
    wrapped_lines: &[WrappedLine],
    needle: &str,
    target_ratio: f64,
) -> Option<usize> {
    let total = wrapped_lines.len().max(1) as f64;
    let probe_full: String = needle.chars().take(60).collect();
    let probe_short: String = needle.chars().take(28).collect();
    let probe_mid: String = if needle.chars().count() > 40 {
        needle.chars().skip(12).take(30).collect()
    } else {
        String::new()
    };

    let mut best: Option<(u8, f64, usize)> = None;
    let mut para_raw = String::new();
    let mut line_starts: Vec<(usize, usize)> = Vec::new();

    let mut eval_para = |raw: &mut String, starts: &mut Vec<(usize, usize)>| {
        if starts.is_empty() {
            raw.clear();
            return;
        }
        let plain = normalize_ws(raw).to_lowercase();
        let total_plain_chars = plain.chars().count().max(1);
        let first_line = starts[0].1;
        let last_line = starts[starts.len() - 1].1;
        raw.clear();
        starts.clear();

        if let Some((score, byte_pos)) =
            score_anchor_para(&plain, needle, &probe_full, &probe_short, &probe_mid)
        {
            let char_pos = plain[..byte_pos].chars().count();
            let span_lines = last_line.saturating_sub(first_line);
            let line_idx = first_line + (char_pos * span_lines) / total_plain_chars;
            let dist = ((line_idx as f64 / total) - target_ratio.clamp(0.0, 1.0)).abs();
            let better = match best {
                None => true,
                Some((bs, bd, _)) => score > bs || (score == bs && dist < bd),
            };
            if better {
                best = Some((score, dist, line_idx));
            }
        }
    };

    for (idx, wline) in wrapped_lines.iter().enumerate() {
        let trimmed = wline.text.trim();
        if trimmed.is_empty() || wline.kind == LineKind::CodeFence {
            eval_para(&mut para_raw, &mut line_starts);
            continue;
        }
        let starts_new_block = matches!(wline.kind, LineKind::Heading(_))
            || (wline.kind == LineKind::ListItem && !wline.soft_wrapped);
        if starts_new_block && !line_starts.is_empty() {
            eval_para(&mut para_raw, &mut line_starts);
        }
        let part = strip_md_block_prefix(trimmed);
        if part.is_empty() {
            continue;
        }
        if !para_raw.is_empty() {
            para_raw.push(' ');
        }
        line_starts.push((para_raw.len(), idx));
        para_raw.push_str(part);
    }
    eval_para(&mut para_raw, &mut line_starts);
    best.map(|(_, _, idx)| idx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::input::KeyCode;
    use ratatui::style::Color;

    fn mk_article(markdown: &str) -> ExtractedArticle {
        ExtractedArticle {
            title: "Doc".into(),
            url: "https://example.com".into(),
            byline: String::new(),
            markdown: markdown.into(),
            html: String::new(),
            scroll_pos: ReaderScrollPos::default(),
        }
    }

    #[test]
    fn wraps_long_markdown_paragraphs_and_preserves_code_blocks() {
        let md = "# Title\n\nThis is a very long paragraph that should wrap cleanly across multiple lines.\n\n```\nlet very_long_code_line = 123456789012345678901234567890;\n```\n";
        let lines = wrap_markdown(md, 24);
        assert!(lines.len() > 5);
        assert!(lines
            .iter()
            .any(|l| l.contains("let very_long_code_line = 123456789012345678901234567890;")));
    }

    #[test]
    fn parses_markdown_links_and_wraps_cleanly() {
        let md = "Read [Rust](https://en.wikipedia.org/wiki/Rust_(programming_language)) and `inline [not](a_link)` here.\n";
        let (lines, links) = parse_and_wrap_markdown(md, 60);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].text, "Rust");
        assert_eq!(
            links[0].url,
            "https://en.wikipedia.org/wiki/Rust_(programming_language)"
        );
        assert!(lines[0].text.contains("Rust"));
        assert!(!lines[0].text.contains("](https://"));
        assert!(lines[0].text.contains("inline [not](a_link)"));
    }

    #[test]
    fn reader_jump_to_link_activates_single_and_multi_matches() {
        let md = "Check [alpha docs](https://a.example) and [almanac guide](https://b.example).\n";
        let mut r = ReaderState::new(mk_article(md));
        r.ensure_wrapped(60);
        r.start_jump(ReaderJumpDest::Link { new_tab: false }, 10, false);

        let outcome = match r.mode {
            ReaderMode::Jump(ref mut j) => j.handle_key(&KeyCode::Char('a'), false, false),
            _ => panic!("expected jump mode"),
        };
        assert!(matches!(outcome, ReaderJumpOutcome::Continue));
        let pills = match r.mode {
            ReaderMode::Jump(ref j) => j.pill_positions(),
            _ => panic!("expected jump mode"),
        };
        assert_eq!(pills.len(), 2);

        let hint_key = pills[0].2;
        let outcome2 = match r.mode {
            ReaderMode::Jump(ref mut j) => j.handle_key(&KeyCode::Char(hint_key), false, false),
            _ => panic!("expected jump mode"),
        };
        assert!(matches!(
            outcome2,
            ReaderJumpOutcome::ActivatedLink { url, new_tab: false } if url == "https://a.example"
        ));
    }

    #[test]
    fn reader_caret_select_and_yank_joins_soft_wraps() {
        use crate::input::caret::{CaretDir, CaretUnit};
        use crate::input::mode::SelectionMode;

        let md = "One two three four five six seven.\n\nSecond paragraph.\n";
        let mut r = ReaderState::new(mk_article(md));
        r.ensure_wrapped(20);
        assert!(r.wrapped_lines.len() >= 3);
        let mut c = ReaderCaret::new(0, 0);
        c.toggle_visual(SelectionMode::Char);
        c.move_caret(&r.wrapped_lines, CaretDir::Forward, CaretUnit::Line, 1);
        c.move_caret(&r.wrapped_lines, CaretDir::Forward, CaretUnit::Word, 1);
        let sel = c.selected_text(&r.wrapped_lines).unwrap();
        assert!(
            !sel.contains('\n'),
            "soft wrap should join with space: {sel:?}"
        );

        // V-LINE selects full lines regardless of cursor column.
        let mut c2 = ReaderCaret::new(0, 4);
        c2.toggle_visual(SelectionMode::Line);
        assert_eq!(
            c2.selected_text(&r.wrapped_lines).unwrap(),
            r.wrapped_lines[0].text
        );
        // Switching V-LINE -> VISUAL preserves selection; pressing v again clears it.
        c2.toggle_visual(SelectionMode::Char);
        assert_eq!(c2.selection_mode, SelectionMode::Char);
        c2.toggle_visual(SelectionMode::Char);
        assert!(!c2.is_selecting());
    }

    #[test]
    fn reader_search_jumps_to_matching_line() {
        let mut r = ReaderState::new(mk_article("alpha\n\nbeta\n\ngamma target\n\ndelta\n"));
        r.ensure_wrapped(60);
        r.search_query = "target".into();
        assert!(r.jump_search(false, 20));
        assert!(r.wrapped_lines[r.current_match_line.unwrap()]
            .text
            .contains("target"));
    }

    #[test]
    fn reader_search_matches_collapses_same_paragraph_with_count() {
        let mut r = ReaderState::new(mk_article(
            "# Intro\n\nFirst para has rust and rust and rust again.\n\n## Details\n\nSecond para mentions rust once.\n",
        ));
        r.ensure_wrapped(60);
        let matches = r.search_matches("rust");
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].count, 3);
        assert_eq!(matches[0].heading, "H1  Intro");
        assert_eq!(matches[1].count, 1);
        assert_eq!(matches[1].heading, "H2  Details");
    }

    #[test]
    fn reader_render_highlights_search_matches() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut r = ReaderState::new(mk_article(
            "First line with needle here.\n\nSecond line with needle too.\n",
        ));
        r.search_query = "needle".into();
        r.current_match_line = Some(0);

        let backend = TestBackend::new(60, 10);
        let mut terminal = Terminal::new(backend).unwrap();
        let km = crate::input::keymap::Keymap::default();
        terminal
            .draw(|frame| {
                let area = frame.area();
                r.render(frame, area, &km);
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        let active_cells = buf
            .content
            .iter()
            .filter(|c| c.bg == Color::Rgb(255, 150, 50))
            .count();
        let other_cells = buf
            .content
            .iter()
            .filter(|c| c.bg == Color::Rgb(245, 205, 65))
            .count();
        assert_eq!(active_cells, "needle".len());
        assert_eq!(other_cells, "needle".len());
    }

    #[test]
    fn reader_scroll_pos_roundtrips_by_anchor_and_ratio() {
        let md = "# Title\n\nParagraph one about birds.\n\n## Middle\n\nParagraph two with [linked architecture](https://example.com) and `code` details.\n\nParagraph three at the end.\n";
        let mut r1 = ReaderState::new(mk_article(md));
        r1.ensure_wrapped(40);
        let target_idx = r1
            .wrapped_lines
            .iter()
            .position(|l| l.text.contains("Paragraph two"))
            .unwrap();
        r1.scroll = target_idx;
        let pos = r1.capture_position(4);
        assert!(pos.anchor.contains("linked architecture"));
        assert!(!pos.anchor.contains("https://example.com"));

        let mut r2 = ReaderState::new(mk_article(md));
        r2.ensure_wrapped(60);
        r2.apply_scroll_pos(&pos, 2);
        assert!(r2.wrapped_lines[r2.scroll].text.contains("Paragraph two"));

        // Fallback to ratio when anchor is absent.
        let mut r3 = ReaderState::new(mk_article(md));
        r3.ensure_wrapped(60);
        r3.apply_scroll_pos(
            &ReaderScrollPos {
                anchor: "nonexistent text".into(),
                ratio: 1.0,
            },
            4,
        );
        assert_eq!(r3.scroll, r3.wrapped_lines.len().saturating_sub(4));
    }

    #[test]
    fn reader_scroll_pos_handles_lists_and_short_repeated_headings() {
        let md = "# Doc\n\n## Usage\n\nIntro mentions usage briefly.\n\n- First list item alpha\n- Second list item beta\n- Third list item gamma with enough characters to anchor\n- Fourth list item delta\n\n## Usage\n\nLater section details.\n";
        let mut r = ReaderState::new(mk_article(md));
        r.ensure_wrapped(60);

        let third_idx = r
            .wrapped_lines
            .iter()
            .position(|l| l.text.contains("Third list item"))
            .unwrap();
        r.scroll = third_idx;
        let pos = r.capture_position(4);
        assert!(pos.anchor.contains("Third list item"));
        assert!(!pos.anchor.contains("Fourth list item"));

        let mut r2 = ReaderState::new(mk_article(md));
        r2.ensure_wrapped(60);
        r2.apply_scroll_pos(&pos, 4);
        assert_eq!(r2.scroll, third_idx);

        let second_usage = r
            .wrapped_lines
            .iter()
            .rposition(|l| l.text == "## Usage")
            .unwrap();
        let mut r3 = ReaderState::new(mk_article(md));
        r3.ensure_wrapped(60);
        r3.apply_scroll_pos(
            &ReaderScrollPos {
                anchor: "Usage".into(),
                ratio: 0.9,
            },
            2,
        );
        assert_eq!(r3.scroll, second_usage);
    }

    #[test]
    fn reader_js_has_no_stray_rust_delimiters() {
        for js in [
            reader_extract_js(),
            reader_overlay_remove_js(true),
            sync_page_scroll_js(&ReaderScrollPos::default()),
        ] {
            assert!(!js.contains("\"#;"), "stray closing raw-string delimiter");
            assert!(!js.contains("r#\""), "stray opening raw-string delimiter");
        }
    }
}
