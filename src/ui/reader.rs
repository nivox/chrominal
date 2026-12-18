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

use crate::ui::{highlight_line_spans, sanitize};

const JS_CAPTURE_POS_FN: &str = r#"
  const capturePos = (container) => {
    const isReader = !!container;
    const scrollTop = isReader ? container.scrollTop : (window.scrollY || 0);
    const maxScroll = isReader
      ? Math.max(0, container.scrollHeight - container.clientHeight)
      : Math.max(0, (document.documentElement ? document.documentElement.scrollHeight : 0) - window.innerHeight);
    const ratio = maxScroll > 0 ? Math.min(1, Math.max(0, scrollTop / maxScroll)) : 0;
    if (scrollTop <= 8) return { anchor: '', ratio: 0 };
    const vpTop = isReader ? container.getBoundingClientRect().top : 0;
    const vpBottom = isReader ? container.getBoundingClientRect().bottom : window.innerHeight;
    const root = container || document.body || document.documentElement;
    let anchor = '';
    let fallbackAnchor = '';
    if (root) {
      const sel = 'h1,h2,h3,h4,p,li,blockquote,pre,td,figcaption';
      for (const el of root.querySelectorAll(sel)) {
        if (!isReader && el.closest && el.closest('nav,aside,footer,header,#__chrominal_reader')) continue;
        if (el.querySelector && el.querySelector('p,li,blockquote,pre,h1,h2,h3,h4')) continue;
        const r = el.getBoundingClientRect();
        if (r.width < 2 || r.height < 2) continue;
        if (r.bottom < vpTop + 8 || r.top > vpBottom) continue;
        const t = (el.innerText || '').replace(/\s+/g, ' ').trim();
        if (t.length >= 20) {
          anchor = t.slice(0, 100);
          break;
        }
        if (!fallbackAnchor && t.length >= 8) {
          fallbackAnchor = t.slice(0, 100);
        }
      }
    }
    return { anchor: anchor || fallbackAnchor, ratio };
  };
"#;

const JS_SCROLL_TO_POS_FN: &str = r#"
  const scrollToPos = (container, pos) => {
    if (!pos) return;
    const isReader = !!container;
    const anchor = (pos.anchor || '').toLowerCase().replace(/\s+/g, ' ').trim();
    const ratio = typeof pos.ratio === 'number' ? Math.min(1, Math.max(0, pos.ratio)) : 0;
    if (anchor.length < 4 && ratio <= 0.001) {
      if (isReader) container.scrollTop = 0;
      else window.scrollTo({ top: 0, behavior: 'instant' });
      return;
    }
    const maxS = isReader
      ? Math.max(0, container.scrollHeight - container.clientHeight)
      : Math.max(0, (document.documentElement ? document.documentElement.scrollHeight : 0) - window.innerHeight);
    if (anchor.length >= 4) {
      const root = container || document.body || document.documentElement;
      const probeFull = anchor.slice(0, 60);
      const probeShort = anchor.slice(0, 28);
      const probeMid = anchor.length > 40 ? anchor.slice(12, 42) : '';
      const baseTop = isReader ? container.getBoundingClientRect().top : 0;
      const curScroll = isReader ? container.scrollTop : (window.scrollY || 0);
      let best = null;
      let bestScore = 0;
      let bestDist = Infinity;
      if (root) {
        const sel = 'h1,h2,h3,h4,p,li,blockquote,pre,td,figcaption';
        for (const el of root.querySelectorAll(sel)) {
          if (!isReader && el.closest && el.closest('#__chrominal_reader')) continue;
          if (el.querySelector && el.querySelector('p,li,blockquote,pre,h1,h2,h3,h4')) continue;
          const r = el.getBoundingClientRect();
          if (r.width < 2 || r.height < 2) continue;
          const txt = (el.innerText || '').toLowerCase().replace(/\s+/g, ' ').trim();
          if (!txt) continue;
          let score = 0;
          if (anchor.length < 16) {
            if (txt === anchor) score = 3;
            else if (txt.includes(anchor)) score = 1;
          } else {
            if (txt.includes(probeFull)) score = 3;
            else if (probeShort.length >= 12 && txt.includes(probeShort)) score = 2;
            else if (probeMid.length >= 12 && txt.includes(probeMid)) score = 1;
          }
          if (score > 0) {
            const elPos = Math.max(0, curScroll + (r.top - baseTop));
            const elRatio = maxS > 0 ? Math.min(1, elPos / maxS) : 0;
            const dist = Math.abs(elRatio - ratio);
            if (score > bestScore || (score === bestScore && dist < bestDist)) {
              bestScore = score;
              bestDist = dist;
              best = el;
            }
          }
        }
      }
      if (best) {
        const r = best.getBoundingClientRect();
        if (isReader) {
          const cr = container.getBoundingClientRect();
          container.scrollTop = Math.max(0, container.scrollTop + Math.round(r.top - cr.top - 24));
        } else {
          window.scrollTo({
            top: Math.max(0, (window.scrollY || 0) + Math.round(r.top - 24)),
            behavior: 'instant'
          });
        }
        return;
      }
    }
    if (isReader) {
      container.scrollTop = Math.round(maxS * ratio);
    } else {
      window.scrollTo({ top: Math.round(maxS * ratio), behavior: 'instant' });
    }
  };
"#;

pub fn reader_extract_js() -> String {
    format!(
        r#"
(() => {{
  /* __chrominal_reader_extract */
  {JS_CAPTURE_POS_FN}
  const activeReader = document.getElementById('__chrominal_reader');
  const scrollPos = capturePos(activeReader);
  const clone = document.body ? document.body.cloneNode(true) : null;
  if (!clone) return JSON.stringify({{ title: document.title || '', url: location.href, byline: '', markdown: '', html: '', scrollPos }});

  const stripSel = 'script,style,noscript,template,svg,iframe,nav,aside,footer,header,form,[role="navigation"],[role="banner"],[role="contentinfo"],[role="complementary"],[aria-hidden="true"],#__chrominal_reader';
  for (const el of clone.querySelectorAll(stripSel)) el.remove();

  // Pick the best article root by semantic tag or paragraph text density.
  let root = clone.querySelector('article') || clone.querySelector('main') || clone.querySelector('[role="main"]');
  if (!root || (root.innerText || '').trim().length < 200) {{
    let best = clone;
    let bestScore = 0;
    for (const cand of clone.querySelectorAll('article,main,section,div')) {{
      let textLen = 0;
      let linkLen = 0;
      for (const p of cand.querySelectorAll('p,li,pre,blockquote')) {{
        textLen += (p.textContent || '').trim().length;
      }}
      for (const a of cand.querySelectorAll('a')) {{
        linkLen += (a.textContent || '').trim().length;
      }}
      if (textLen < 120) continue;
      const linkRatio = linkLen / Math.max(1, textLen);
      const score = textLen * (1 - Math.min(0.85, linkRatio));
      if (score > bestScore) {{
        bestScore = score;
        best = cand;
      }}
    }}
    root = best;
  }}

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

  const inlineText = (node) => {{
    if (node.nodeType === 3) return (node.nodeValue || '').replace(/\s+/g, ' ');
    if (node.nodeType !== 1) return '';
    const tag = node.tagName.toUpperCase();
    if (tag === 'BR') return '\n';
    if (tag === 'CODE') return '`' + (node.textContent || '').trim() + '`';
    if (tag === 'A') {{
      const txt = Array.from(node.childNodes).map(inlineText).join('').trim();
      const href = node.getAttribute('href') || '';
      if (!txt) return '';
      if (href && /^https?:\/\//i.test(href)) return `[${{txt}}](${{href}})`;
      return txt;
    }}
    if (tag === 'IMG') {{
      const alt = (node.getAttribute('alt') || '').trim();
      return alt ? `[Image: ${{alt}}]` : '';
    }}
    return Array.from(node.childNodes).map(inlineText).join('');
  }};

  const walk = (node) => {{
    if (!node || node.nodeType !== 1) return;
    const tag = node.tagName.toUpperCase();
    if (tag === 'H1' || tag === 'H2' || tag === 'H3' || tag === 'H4') {{
      const lvl = Math.min(4, Math.max(2, parseInt(tag[1], 10)));
      const t = (node.textContent || '').replace(/\s+/g, ' ').trim();
      if (t && t !== title) {{
        md.push('#'.repeat(lvl) + ' ' + t);
        md.push('');
      }}
      return;
    }}
    if (tag === 'PRE') {{
      const code = (node.textContent || '').replace(/\r\n/g, '\n').trimEnd();
      if (code) {{
        md.push('```');
        md.push(code);
        md.push('```');
        md.push('');
      }}
      return;
    }}
    if (tag === 'BLOCKQUOTE') {{
      const t = (node.textContent || '').replace(/\s+/g, ' ').trim();
      if (t) {{
        md.push('> ' + t);
        md.push('');
      }}
      return;
    }}
    if (tag === 'UL' || tag === 'OL') {{
      let n = 1;
      for (const li of node.children) {{
        if (li.tagName && li.tagName.toUpperCase() === 'LI') {{
          const t = inlineText(li).replace(/\s+/g, ' ').trim();
          if (t) {{
            md.push((tag === 'OL' ? `${{n}}. ` : '- ') + t);
            n++;
          }}
        }}
      }}
      md.push('');
      return;
    }}
    if (tag === 'P') {{
      const t = inlineText(node).replace(/\s+/g, ' ').trim();
      if (t) {{
        md.push(t);
        md.push('');
      }}
      return;
    }}
    for (const child of node.children) walk(child);
  }};

  walk(root);
  if (md.length <= 5) {{
    const fallback = (root.innerText || document.body.innerText || '').trim();
    if (fallback) md.push(fallback);
  }}

  return JSON.stringify({{
    title,
    url: location.href,
    byline,
    markdown: md.join('\n').replace(/\n{{3,}}/g, '\n\n').trim() + '\n',
    html: root.innerHTML || '',
    scrollPos
  }});
}})()
"#
    )
}

pub fn reader_overlay_remove_js(sync_page: bool) -> String {
    let sync_call = if sync_page {
        "if (pos) scrollToPos(null, pos);"
    } else {
        ""
    };
    format!(
        r#"
(() => {{
  {JS_CAPTURE_POS_FN}
  {JS_SCROLL_TO_POS_FN}
  const el = document.getElementById('__chrominal_reader');
  const pos = el ? capturePos(el) : null;
  if (el) el.remove();
  if (document.documentElement) document.documentElement.style.overflow = '';
  if (document.body) document.body.style.overflow = '';
  {sync_call}
  if (window.__chrominalReportScroll) window.__chrominalReportScroll();
  return JSON.stringify(pos || {{ anchor: '', ratio: 0 }});
}})()
"#
    )
}

pub fn sync_page_scroll_js(pos: &ReaderScrollPos) -> String {
    let anchor_js = serde_json::to_string(&pos.anchor).unwrap_or_else(|_| "\"\"".into());
    let ratio = pos.ratio.clamp(0.0, 1.0);
    format!(
        r#"
(() => {{
  {JS_SCROLL_TO_POS_FN}
  scrollToPos(null, {{ anchor: {anchor_js}, ratio: {ratio} }});
}})()
"#
    )
}

pub fn reader_overlay_mount_js(art: &ExtractedArticle, pos: Option<&ReaderScrollPos>) -> String {
    let t_js = serde_json::to_string(&art.title).unwrap_or_else(|_| "\"\"".into());
    let u_js = serde_json::to_string(&art.url).unwrap_or_else(|_| "\"\"".into());
    let b_js = serde_json::to_string(&art.byline).unwrap_or_else(|_| "\"\"".into());
    let h_js = serde_json::to_string(&art.html).unwrap_or_else(|_| "\"\"".into());
    let sync_stmt = if let Some(p) = pos {
        let a_js = serde_json::to_string(&p.anchor).unwrap_or_else(|_| "\"\"".into());
        let ratio = p.ratio.clamp(0.0, 1.0);
        format!("scrollToPos(root, {{ anchor: {a_js}, ratio: {ratio} }});")
    } else {
        String::new()
    };
    format!(
        r#"
(() => {{
  {JS_SCROLL_TO_POS_FN}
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
    #__chrominal_reader ::selection {{ background: #f5cd41; color: #141418; }}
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
  {sync_stmt}
  if (window.__chrominalReportScroll) window.__chrominalReportScroll();
  root.focus();
}})()
"#
    )
}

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
pub struct ReaderState {
    pub article: ExtractedArticle,
    pub scroll: usize,
    pub search_query: String,
    pub current_match_line: Option<usize>,
    pub last_rendered_width: u16,
    pending_sync: Option<ReaderScrollPos>,
    wrapped_lines: Vec<String>,
}

impl ReaderState {
    pub fn new(article: ExtractedArticle) -> Self {
        Self {
            article,
            scroll: 0,
            search_query: String::new(),
            current_match_line: None,
            last_rendered_width: 0,
            pending_sync: None,
            wrapped_lines: Vec::new(),
        }
    }

    pub fn new_at(article: ExtractedArticle, pos: ReaderScrollPos) -> Self {
        let mut s = Self::new(article);
        s.pending_sync = Some(pos);
        s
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
            if self.wrapped_lines[idx].to_lowercase().contains(&q) {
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
        let mut in_code = false;
        let mut buf: Vec<(usize, &str)> = Vec::new();

        for (idx, line) in self.wrapped_lines.iter().enumerate() {
            if out.len() >= 200 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.starts_with("```") {
                flush_reader_para(&mut buf, &q_lower, &current_heading, total, &mut out);
                in_code = !in_code;
                continue;
            }
            if trimmed.is_empty() {
                flush_reader_para(&mut buf, &q_lower, &current_heading, total, &mut out);
                continue;
            }
            if !in_code {
                if let Some(hlabel) = parse_markdown_heading(trimmed) {
                    flush_reader_para(&mut buf, &q_lower, &current_heading, total, &mut out);
                    current_heading = hlabel;
                    buf.push((idx, trimmed));
                    flush_reader_para(&mut buf, &q_lower, &current_heading, total, &mut out);
                    continue;
                }
                if is_list_item_start(line) && !buf.is_empty() {
                    flush_reader_para(&mut buf, &q_lower, &current_heading, total, &mut out);
                }
            }
            buf.push((idx, trimmed));
        }
        flush_reader_para(&mut buf, &q_lower, &current_heading, total, &mut out);
        out.truncate(200);
        out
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
        if let Some(pos) = self.pending_sync.take() {
            self.apply_scroll_pos(&pos, vis_h);
        }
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
        let q_hl = self.search_query.trim();
        let hl_default = Style::default()
            .fg(Color::Rgb(20, 20, 24))
            .bg(Color::Rgb(245, 205, 65))
            .add_modifier(Modifier::BOLD);
        let hl_active = Style::default()
            .fg(Color::Rgb(15, 18, 24))
            .bg(Color::Rgb(255, 150, 50))
            .add_modifier(Modifier::BOLD);
        let mut styled_lines: Vec<Line<'static>> = Vec::with_capacity(end - self.scroll);
        for (offset, raw) in self.wrapped_lines[self.scroll..end].iter().enumerate() {
            let abs_line = self.scroll + offset;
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
            let clean = sanitize(raw);
            if !q_hl.is_empty() {
                let hl = if self.current_match_line == Some(abs_line) {
                    hl_active
                } else {
                    hl_default
                };
                styled_lines.push(highlight_line_spans(&clean, q_hl, style, hl));
            } else {
                styled_lines.push(Line::from(Span::styled(clean, style)));
            }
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
        let footer_text = if !q_hl.is_empty() {
            format!(
                " /{} | n/N next/prev | / search | j/k scroll | Tab HTML overlay | q close   {pct}%",
                sanitize(q_hl)
            )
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
        edit_in_external_editor(&self.article.markdown, "md").map(|_| ())
    }
}

pub fn edit_in_external_editor(initial: &str, ext: &str) -> Result<String, String> {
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

fn parse_markdown_heading(trimmed: &str) -> Option<String> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=4).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
        let text: String = trimmed[hashes + 1..].trim().chars().take(90).collect();
        if !text.is_empty() {
            return Some(format!("H{hashes}  {text}"));
        }
    }
    None
}

fn is_list_item_start(line: &str) -> bool {
    if line.starts_with("- ") || line.starts_with("* ") {
        return true;
    }
    let digits = line.bytes().take_while(|b| b.is_ascii_digit()).count();
    digits > 0 && line[digits..].starts_with(". ")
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

fn parse_md_link(chars: &[char], start: usize) -> Option<(usize, usize)> {
    if chars.get(start) != Some(&'[') {
        return None;
    }
    let close_br = chars[start + 1..].iter().position(|&c| c == ']')?;
    let close_idx = start + 1 + close_br;
    if chars.get(close_idx + 1) != Some(&'(') {
        return None;
    }
    let close_par = chars[close_idx + 2..].iter().position(|&c| c == ')')?;
    Some((close_idx, close_idx + 2 + close_par + 1))
}

fn strip_markdown_inline(line: &str) -> String {
    let s = strip_md_block_prefix(line);
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '`' {
            i += 1;
            continue;
        }
        if let Some((close_idx, next_i)) = parse_md_link(&chars, i) {
            out.extend(
                chars[i + 1..close_idx]
                    .iter()
                    .copied()
                    .filter(|&c| c != '`'),
            );
            i = next_i;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    normalize_ws(&out)
}

fn extract_viewport_anchor(wrapped_lines: &[String], scroll: usize) -> String {
    let start = scroll.min(wrapped_lines.len());
    let scan_end = (start + 12).min(wrapped_lines.len());
    let mut fallback = String::new();
    let mut raw_parts: Vec<&str> = Vec::new();

    let flush_block = |parts: &mut Vec<&str>, fb: &mut String| -> Option<String> {
        if parts.is_empty() {
            return None;
        }
        let text: String = strip_markdown_inline(&parts.join(" "))
            .chars()
            .take(100)
            .collect();
        parts.clear();
        if text.chars().count() >= 20 {
            return Some(text);
        }
        if fb.is_empty() && text.chars().count() >= 8 {
            *fb = text;
        }
        None
    };

    for line in &wrapped_lines[start..scan_end] {
        let trimmed = line.trim();
        let is_skip = trimmed.is_empty()
            || trimmed.starts_with("```")
            || trimmed.starts_with("> Source:")
            || trimmed.starts_with("> Author:");
        if is_skip {
            if let Some(good) = flush_block(&mut raw_parts, &mut fallback) {
                return good;
            }
            continue;
        }
        let starts_new_block =
            parse_markdown_heading(trimmed).is_some() || is_list_item_start(line);
        if starts_new_block && !raw_parts.is_empty() {
            if let Some(good) = flush_block(&mut raw_parts, &mut fallback) {
                return good;
            }
        }
        raw_parts.push(strip_md_block_prefix(trimmed));
        if raw_parts.len() >= 3 {
            if let Some(good) = flush_block(&mut raw_parts, &mut fallback) {
                return good;
            }
        }
    }
    flush_block(&mut raw_parts, &mut fallback).unwrap_or(fallback)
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

fn find_anchor_line(wrapped_lines: &[String], needle: &str, target_ratio: f64) -> Option<usize> {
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
        let plain = strip_markdown_inline(raw).to_lowercase();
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

    for (idx, line) in wrapped_lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("```") {
            eval_para(&mut para_raw, &mut line_starts);
            continue;
        }
        let starts_new_block =
            parse_markdown_heading(trimmed).is_some() || is_list_item_start(line);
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
    fn reader_search_jumps_to_matching_line() {
        let mut r = ReaderState::new(mk_article("alpha\nbeta\ngamma target\ndelta\n"));
        r.ensure_wrapped(60);
        r.search_query = "target".into();
        assert!(r.jump_search(false, 20));
        assert_eq!(r.current_match_line, Some(2));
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
        terminal
            .draw(|frame| {
                let area = frame.area();
                r.render(frame, area);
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
            .position(|l| l.contains("Paragraph two"))
            .unwrap();
        r1.scroll = target_idx;
        let pos = r1.capture_position(4);
        assert!(pos.anchor.contains("linked architecture"));
        assert!(!pos.anchor.contains("https://example.com"));

        let mut r2 = ReaderState::new(mk_article(md));
        r2.ensure_wrapped(60);
        r2.apply_scroll_pos(&pos, 4);
        assert!(r2.wrapped_lines[r2.scroll].contains("Paragraph two"));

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

        // Capture on third list item: must not merge fourth list item into anchor.
        let third_idx = r
            .wrapped_lines
            .iter()
            .position(|l| l.contains("Third list item"))
            .unwrap();
        r.scroll = third_idx;
        let pos = r.capture_position(4);
        assert!(pos.anchor.contains("Third list item"));
        assert!(!pos.anchor.contains("Fourth list item"));

        // Restoring that anchor must land on third_idx, not first list item.
        let mut r2 = ReaderState::new(mk_article(md));
        r2.ensure_wrapped(60);
        r2.apply_scroll_pos(&pos, 4);
        assert_eq!(r2.scroll, third_idx);

        // Short repeated heading "Usage" near the bottom must pick the second "## Usage".
        let second_usage = r
            .wrapped_lines
            .iter()
            .rposition(|l| l == "## Usage")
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
}
