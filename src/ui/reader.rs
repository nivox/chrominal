use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::process::Command;

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};
use ratatui::Frame;
use serde_json::Value;

use crate::ui::sanitize;

pub const READER_EXTRACT_JS: &str = r#"
(() => {
  /* __chrominal_reader_extract */
  const clone = document.body ? document.body.cloneNode(true) : null;
  if (!clone) return JSON.stringify({ title: document.title || '', url: location.href, byline: '', markdown: '', html: '' });

  const stripSel = 'script,style,noscript,template,svg,iframe,nav,aside,footer,header,form,[role="navigation"],[role="banner"],[role="contentinfo"],[role="complementary"],[aria-hidden="true"],#__chrominal_reader';
  for (const el of clone.querySelectorAll(stripSel)) el.remove();

  // Pick the best article root by semantic tag or paragraph text density.
  let root = clone.querySelector('article') || clone.querySelector('main') || clone.querySelector('[role="main"]');
  if (!root || (root.innerText || '').trim().length < 200) {
    let best = clone;
    let bestScore = 0;
    for (const cand of clone.querySelectorAll('article,main,section,div')) {
      let textLen = 0;
      let linkLen = 0;
      for (const p of cand.querySelectorAll('p,li,pre,blockquote')) {
        textLen += (p.textContent || '').trim().length;
      }
      for (const a of cand.querySelectorAll('a')) {
        linkLen += (a.textContent || '').trim().length;
      }
      if (textLen < 120) continue;
      const linkRatio = linkLen / Math.max(1, textLen);
      const score = textLen * (1 - Math.min(0.85, linkRatio));
      if (score > bestScore) {
        bestScore = score;
        best = cand;
      }
    }
    root = best;
  }

  const title = (
    (document.querySelector('h1') && document.querySelector('h1').innerText)
    || document.title
    || location.href
  ).replace(/\s+/g, ' ').trim();
  const bylineEl = document.querySelector('[rel="author"], .byline, .author, meta[name="author"]');
  const byline = bylineEl
    ? (bylineEl.getAttribute('content') || bylineEl.innerText || '').replace(/\s+/g, ' ').trim()
    : '';

  const md = [];
  md.push('# ' + title);
  md.push('');
  md.push('> Source: ' + location.href);
  if (byline) md.push('> Author: ' + byline);
  md.push('');

  const inlineText = (node) => {
    if (node.nodeType === 3) return (node.nodeValue || '').replace(/\s+/g, ' ');
    if (node.nodeType !== 1) return '';
    const tag = node.tagName.toUpperCase();
    if (tag === 'BR') return '\n';
    if (tag === 'CODE') return '`' + (node.textContent || '').trim() + '`';
    if (tag === 'A') {
      const txt = Array.from(node.childNodes).map(inlineText).join('').trim();
      const href = node.getAttribute('href') || '';
      if (!txt) return '';
      if (href && /^https?:\/\//i.test(href)) return `[${txt}](${href})`;
      return txt;
    }
    if (tag === 'IMG') {
      const alt = (node.getAttribute('alt') || '').trim();
      return alt ? `[Image: ${alt}]` : '';
    }
    return Array.from(node.childNodes).map(inlineText).join('');
  };

  const walk = (node) => {
    if (!node || node.nodeType !== 1) return;
    const tag = node.tagName.toUpperCase();
    if (tag === 'H1' || tag === 'H2' || tag === 'H3' || tag === 'H4') {
      const lvl = Math.min(4, Math.max(2, parseInt(tag[1], 10)));
      const t = (node.textContent || '').replace(/\s+/g, ' ').trim();
      if (t && t !== title) {
        md.push('#'.repeat(lvl) + ' ' + t);
        md.push('');
      }
      return;
    }
    if (tag === 'PRE') {
      const code = (node.textContent || '').replace(/\r\n/g, '\n').trimEnd();
      if (code) {
        md.push('```');
        md.push(code);
        md.push('```');
        md.push('');
      }
      return;
    }
    if (tag === 'BLOCKQUOTE') {
      const t = (node.textContent || '').replace(/\s+/g, ' ').trim();
      if (t) {
        md.push('> ' + t);
        md.push('');
      }
      return;
    }
    if (tag === 'UL' || tag === 'OL') {
      let n = 1;
      for (const li of node.children) {
        if (li.tagName && li.tagName.toUpperCase() === 'LI') {
          const t = inlineText(li).replace(/\s+/g, ' ').trim();
          if (t) {
            md.push((tag === 'OL' ? `${n}. ` : '- ') + t);
            n++;
          }
        }
      }
      md.push('');
      return;
    }
    if (tag === 'P') {
      const t = inlineText(node).replace(/\s+/g, ' ').trim();
      if (t) {
        md.push(t);
        md.push('');
      }
      return;
    }
    for (const child of node.children) walk(child);
  };

  walk(root);
  if (md.length <= 5) {
    const fallback = (root.innerText || document.body.innerText || '').trim();
    if (fallback) md.push(fallback);
  }

  return JSON.stringify({
    title,
    url: location.href,
    byline,
    markdown: md.join('\n').replace(/\n{3,}/g, '\n\n').trim() + '\n',
    html: root.innerHTML || ''
  });
})()
"#;

pub const READER_OVERLAY_REMOVE_JS: &str = r#"
(() => {
  const el = document.getElementById('__chrominal_reader');
  if (el) el.remove();
  if (document.documentElement) document.documentElement.style.overflow = '';
  if (document.body) document.body.style.overflow = '';
})()
"#;

pub fn reader_overlay_mount_js(title: &str, url: &str, byline: &str, html: &str) -> String {
    let t_js = serde_json::to_string(title).unwrap_or_else(|_| "\"\"".into());
    let u_js = serde_json::to_string(url).unwrap_or_else(|_| "\"\"".into());
    let b_js = serde_json::to_string(byline).unwrap_or_else(|_| "\"\"".into());
    let h_js = serde_json::to_string(html).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"
(() => {{
  const old = document.getElementById('__chrominal_reader');
  if (old) old.remove();
  const root = document.createElement('div');
  root.id = '__chrominal_reader';
  root.style.cssText = 'position:fixed;inset:0;z-index:2147483647;background:#16181d;color:#e2e5ec;overflow-y:auto;padding:40px 24px 96px;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif;font-size:18px;line-height:1.7;box-sizing:border-box;';
  const style = document.createElement('style');
  style.textContent = `
    #__chrominal_reader .cr-inner {{ max-width: 72ch; margin: 0 auto; }}
    #__chrominal_reader h1 {{ font-size: 1.9em; line-height: 1.25; margin: 0 0 12px; color: #f5f7fb; }}
    #__chrominal_reader h2, #__chrominal_reader h3, #__chrominal_reader h4 {{ color: #9cdcfe; margin-top: 1.6em; line-height: 1.3; }}
    #__chrominal_reader a {{ color: #7cc4fa; text-decoration: underline; }}
    #__chrominal_reader pre {{ background: #0f1115; padding: 14px 16px; border-radius: 6px; overflow-x: auto; font-size: 0.88em; line-height: 1.5; }}
    #__chrominal_reader code {{ background: #232730; padding: 2px 5px; border-radius: 4px; font-size: 0.9em; }}
    #__chrominal_reader pre code {{ background: transparent; padding: 0; }}
    #__chrominal_reader blockquote {{ border-left: 3px solid #569cd6; margin: 1em 0; padding: 4px 16px; color: #b5bcc9; }}
    #__chrominal_reader img {{ max-width: 100%; height: auto; border-radius: 4px; }}
    #__chrominal_reader .cr-meta {{ font-size: 0.82em; color: #8c95a6; margin-bottom: 24px; padding-bottom: 12px; border-bottom: 1px solid #2b303b; }}
  `;
  root.appendChild(style);
  const inner = document.createElement('div');
  inner.className = 'cr-inner';
  const h1 = document.createElement('h1');
  h1.textContent = {t_js};
  inner.appendChild(h1);
  const meta = document.createElement('div');
  meta.className = 'cr-meta';
  const by = {b_js};
  meta.textContent = by ? (by + '  •  ' + {u_js}) : {u_js};
  inner.appendChild(meta);
  const body = document.createElement('div');
  body.innerHTML = {h_js};
  inner.appendChild(body);
  root.appendChild(inner);
  document.documentElement.style.overflow = 'hidden';
  document.body.appendChild(root);
  root.focus();
}})()
"#
    )
}

#[derive(Debug, Clone)]
pub struct ExtractedArticle {
    pub title: String,
    pub url: String,
    pub byline: String,
    pub markdown: String,
    pub html: String,
}

impl ExtractedArticle {
    pub fn from_json(raw: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(raw).ok()?;
        let markdown = v.get("markdown")?.as_str()?.to_string();
        if markdown.trim().is_empty() {
            return None;
        }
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
        })
    }
}

#[derive(Debug, Clone)]
pub struct ReaderState {
    pub article: ExtractedArticle,
    pub scroll: usize,
    pub searching: bool,
    pub search_query: String,
    pub last_rendered_width: u16,
    wrapped_lines: Vec<String>,
}

impl ReaderState {
    pub fn new(article: ExtractedArticle) -> Self {
        Self {
            article,
            scroll: 0,
            searching: false,
            search_query: String::new(),
            last_rendered_width: 0,
            wrapped_lines: Vec::new(),
        }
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

    pub fn jump_search(&mut self, backward: bool) -> bool {
        if self.search_query.is_empty() || self.wrapped_lines.is_empty() {
            return false;
        }
        let q = self.search_query.to_lowercase();
        let n = self.wrapped_lines.len();
        for step in 1..=n {
            let idx = if backward {
                (self.scroll + n - step) % n
            } else {
                (self.scroll + step) % n
            };
            if self.wrapped_lines[idx].to_lowercase().contains(&q) {
                self.scroll = idx;
                return true;
            }
        }
        false
    }

    fn ensure_wrapped(&mut self, content_w: u16) {
        if self.last_rendered_width == content_w && !self.wrapped_lines.is_empty() {
            return;
        }
        self.last_rendered_width = content_w;
        self.wrapped_lines = wrap_markdown(&self.article.markdown, content_w.max(20) as usize);
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect) {
        frame.render_widget(Clear, area);
        let bg = Color::Rgb(20, 22, 28);
        frame.render_widget(Block::default().style(Style::default().bg(bg)), area);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(1),
            ])
            .split(area);

        // Header
        let header_style = Style::default()
            .fg(Color::Rgb(235, 238, 245))
            .bg(Color::Rgb(34, 40, 52))
            .add_modifier(Modifier::BOLD);
        let title = sanitize(&self.article.title);
        let header = Line::from(vec![
            Span::styled(
                " READER ",
                Style::default()
                    .fg(Color::Rgb(15, 18, 24))
                    .bg(Color::Rgb(95, 195, 155))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" {title}"), header_style),
        ]);
        frame.render_widget(Paragraph::new(header).style(header_style), chunks[0]);

        // Centered reading column
        let max_col_w = chunks[1].width.saturating_sub(4).clamp(20, 88);
        let pad_x = chunks[1].width.saturating_sub(max_col_w) / 2;
        let body_area = Rect::new(
            chunks[1].x + pad_x,
            chunks[1].y,
            max_col_w,
            chunks[1].height,
        );
        self.ensure_wrapped(max_col_w);

        let vis_h = body_area.height as usize;
        let max_scroll = self.wrapped_lines.len().saturating_sub(vis_h.max(1));
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
        let end = (self.scroll + vis_h).min(self.wrapped_lines.len());
        let mut in_code = false;
        for line in &self.wrapped_lines[..self.scroll] {
            if line.trim_start().starts_with("```") {
                in_code = !in_code;
            }
        }
        let mut styled_lines: Vec<Line<'static>> = Vec::with_capacity(end - self.scroll);
        for raw in &self.wrapped_lines[self.scroll..end] {
            let trimmed = raw.trim_start();
            if trimmed.starts_with("```") {
                in_code = !in_code;
                styled_lines.push(Line::from(Span::styled(
                    "─".repeat(max_col_w.min(48) as usize),
                    Style::default().fg(Color::Rgb(70, 78, 92)),
                )));
                continue;
            }
            let style = if in_code {
                Style::default().fg(Color::Rgb(155, 215, 145))
            } else if trimmed.starts_with("# ") {
                Style::default()
                    .fg(Color::Rgb(245, 248, 255))
                    .add_modifier(Modifier::BOLD)
            } else if trimmed.starts_with("##") {
                Style::default()
                    .fg(Color::Rgb(125, 200, 250))
                    .add_modifier(Modifier::BOLD)
            } else if trimmed.starts_with("> ") {
                Style::default()
                    .fg(Color::Rgb(150, 160, 178))
                    .add_modifier(Modifier::ITALIC)
            } else {
                Style::default().fg(Color::Rgb(220, 224, 232))
            };
            styled_lines.push(Line::from(Span::styled(sanitize(raw), style)));
        }
        frame.render_widget(
            Paragraph::new(styled_lines).style(Style::default().bg(bg)),
            body_area,
        );

        // Footer
        let pct = if self.wrapped_lines.len() <= vis_h {
            100
        } else {
            ((self.scroll * 100) / max_scroll.max(1)).min(100)
        };
        let footer_text = if self.searching {
            format!(" /{}█", sanitize(&self.search_query))
        } else {
            format!(
                " j/k scroll | d/u half-page | / search | Tab HTML overlay | Ctrl-G $EDITOR | y yank | q close   {pct}%"
            )
        };
        frame.render_widget(
            Paragraph::new(footer_text).style(
                Style::default()
                    .fg(Color::Rgb(185, 192, 205))
                    .bg(Color::Rgb(30, 34, 44)),
            ),
            chunks[2],
        );
    }

    pub fn open_in_editor(&self) -> Result<(), String> {
        let editor = env::var("VISUAL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| env::var("EDITOR").ok().filter(|s| !s.trim().is_empty()))
            .unwrap_or_else(|| "vi".to_string());
        let mut parts = editor.split_whitespace();
        let bin = parts
            .next()
            .ok_or_else(|| "empty $EDITOR value".to_string())?;
        let extra_args: Vec<&str> = parts.collect();

        let path = env::temp_dir().join(format!("chrominal-reader-{}.md", std::process::id()));
        let _ = fs::remove_file(&path);
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| format!("failed to create reader temp file: {e}"))?;
        f.write_all(self.article.markdown.as_bytes())
            .map_err(|e| format!("failed to write reader temp file: {e}"))?;
        drop(f);

        let status = Command::new(bin)
            .args(extra_args)
            .arg(&path)
            .status()
            .map_err(|e| format!("failed to launch {bin}: {e}"));
        let _ = fs::remove_file(&path);
        match status {
            Ok(s) if s.success() => Ok(()),
            Ok(s) => Err(format!("{bin} exited with {s}")),
            Err(e) => Err(e),
        }
    }
}

pub fn wrap_markdown(md: &str, max_w: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_code = false;
    for line in md.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            out.push(line.to_string());
            continue;
        }
        if in_code || line.is_empty() || line.chars().count() <= max_w {
            out.push(line.to_string());
            continue;
        }
        let prefix = if trimmed.starts_with("> ") {
            "> "
        } else if trimmed.starts_with("- ") {
            "  "
        } else {
            ""
        };
        let mut cur = String::new();
        for word in line.split_whitespace() {
            let add_len = if cur.is_empty() {
                word.chars().count()
            } else {
                1 + word.chars().count()
            };
            if !cur.is_empty() && cur.chars().count() + add_len > max_w {
                out.push(cur);
                cur = format!("{prefix}{word}");
            } else {
                if !cur.is_empty() {
                    cur.push(' ');
                }
                cur.push_str(word);
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn reader_search_jumps_to_matching_line() {
        let art = ExtractedArticle {
            title: "Doc".into(),
            url: "https://example.com".into(),
            byline: String::new(),
            markdown: "alpha\nbeta\ngamma target\ndelta\n".into(),
            html: String::new(),
        };
        let mut r = ReaderState::new(art);
        r.ensure_wrapped(60);
        r.search_query = "target".into();
        assert!(r.jump_search(false));
        assert_eq!(r.scroll, 2);
    }
}
