use std::collections::HashSet;

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use serde_json::Value;

pub const HINT_ALPHABET: &[char] = &[
    's', 'a', 'd', 'f', 'j', 'k', 'l', 'e', 'w', 'c', 'm', 'p', 'g', 'h',
];

pub const HINTS_QUERY_JS: &str = r#"
(() => {
  /* __chrominal_hints */
  const selector = 'a[href],button,input,select,textarea,[role="button"],[role="link"],[role="tab"],[role="menuitem"],[role="searchbox"],[onclick],[tabindex]:not([tabindex="-1"]),label,summary';
  const items = [];
  const vw = window.innerWidth || 800;
  const vh = window.innerHeight || 600;
  const accessibleName = (el) => {
    const raw = el.getAttribute('aria-label')
      || el.innerText
      || el.getAttribute('title')
      || el.getAttribute('placeholder')
      || (el.querySelector && el.querySelector('img[alt]') ? el.querySelector('img[alt]').getAttribute('alt') : '')
      || '';
    return raw.replace(/\s+/g, ' ').trim();
  };
  const computeScore = (el, rect, editable, name) => {
    let score = 0;
    const inChrome = !!(el.closest && el.closest('header,nav,aside,footer,[role="navigation"],[role="banner"],[role="contentinfo"],[role="complementary"]'));
    const inMain = !inChrome && !!(el.closest && el.closest('main,article,[role="main"]'));
    if (inMain) score += 100;
    if (inChrome) score -= 40;
    const tag = (el.tagName || '').toUpperCase();
    const role = (el.getAttribute && el.getAttribute('role') || '').toLowerCase();
    if (tag === 'SUMMARY' || (el.closest && el.closest('h1,h2,h3')) || (el.querySelector && el.querySelector('h1,h2,h3'))) {
      score += 40;
    }
    if (editable || role === 'searchbox') score += 30;
    if ((tag === 'BUTTON' || role === 'button' || (tag === 'INPUT' && (el.type || '').toLowerCase() === 'submit')) && name.length > 0) {
      score += 20;
    }
    if (name.length === 0 && rect.width < 32 && rect.height < 32) {
      score -= 20;
    }
    // Slight preference for links in the upper-middle reading zone.
    const yRatio = Math.min(1, Math.max(0, (rect.top + rect.height / 2) / vh));
    score += Math.round((1 - Math.abs(yRatio - 0.35)) * 12);
    return score;
  };
  const visit = (root, ox, oy) => {
    const els = root.querySelectorAll(selector);
    for (const el of els) {
      if (el.disabled || el.getAttribute('aria-disabled') === 'true') continue;
      if (el.closest && el.closest('[aria-hidden="true"]')) continue;
      const rect = el.getBoundingClientRect();
      if (rect.width < 2 || rect.height < 2) continue;
      const left = rect.left + ox;
      const top = rect.top + oy;
      const cx = left + rect.width / 2;
      const cy = top + rect.height / 2;
      if (cx < 0 || cy < 0 || cx > vw || cy > vh) continue;
      const style = window.getComputedStyle(el);
      if (style.visibility === 'hidden' || style.display === 'none' || style.pointerEvents === 'none' || parseFloat(style.opacity) === 0) continue;
      const hit = root.elementFromPoint ? root.elementFromPoint(cx - ox, cy - oy) : null;
      if (hit && hit !== el && !el.contains(hit) && !hit.contains(el)) continue;
      const tag = (el.tagName || '').toUpperCase();
      const editable = tag === 'TEXTAREA' || !!el.isContentEditable || (tag === 'INPUT' && !['button','submit','reset','checkbox','radio','hidden'].includes((el.type||'text').toLowerCase()));
      const name = accessibleName(el);
      const priority = computeScore(el, rect, editable, name);
      const rx = Math.round(cx);
      const ry = Math.round(cy);
      const href = el.href || '';
      const entry = {
        x: rx,
        y: ry,
        left: Math.round(left),
        top: Math.round(top),
        editable,
        href,
        priority,
        nameLen: name.length
      };
      const dupPos = items.findIndex((p) => Math.abs(p.x - rx) <= 4 && Math.abs(p.y - ry) <= 4);
      if (dupPos !== -1) {
        if ((editable && !items[dupPos].editable) || priority > items[dupPos].priority) {
          items[dupPos] = entry;
        }
      } else if (href) {
        const dupHref = items.findIndex((p) => p.href === href && Math.abs(p.y - ry) <= 180 && Math.abs(p.x - rx) <= 400);
        if (dupHref !== -1) {
          if (entry.nameLen > items[dupHref].nameLen || (entry.nameLen === items[dupHref].nameLen && priority > items[dupHref].priority)) {
            items[dupHref] = entry;
          }
        } else {
          items.push(entry);
        }
      } else {
        items.push(entry);
      }
      if (el.shadowRoot) visit(el.shadowRoot, ox, oy);
    }
    for (const iframe of root.querySelectorAll('iframe')) {
      try {
        if (iframe.contentDocument) {
          const r = iframe.getBoundingClientRect();
          visit(iframe.contentDocument, ox + r.left, oy + r.top);
        }
      } catch (_) {}
    }
  };
  visit(document, 0, 0);
  return JSON.stringify({ items, scrollX: Math.round(window.scrollX), scrollY: Math.round(window.scrollY) });
})()
"#;

pub const INPUTS_QUERY_JS: &str = r#"
(() => {
  /* __chrominal_inputs */
  const selector = 'input,textarea,[contenteditable=""],[contenteditable="true"],[role="textbox"],[role="searchbox"]';
  const items = [];
  const vw = window.innerWidth || 800;
  const vh = window.innerHeight || 600;
  const visit = (root, ox, oy) => {
    for (const el of root.querySelectorAll(selector)) {
      if (el.disabled || el.readOnly || el.getAttribute('aria-disabled') === 'true') continue;
      if (el.closest && el.closest('[aria-hidden="true"]')) continue;
      const tag = (el.tagName || '').toUpperCase();
      if (tag === 'INPUT' && ['button','submit','reset','checkbox','radio','hidden','file'].includes((el.type||'text').toLowerCase())) continue;
      const rect = el.getBoundingClientRect();
      if (rect.width < 4 || rect.height < 4) continue;
      const left = rect.left + ox;
      const top = rect.top + oy;
      const cx = left + rect.width / 2;
      const cy = top + rect.height / 2;
      if (cx < 0 || cy < 0 || cx > vw || cy > vh) continue;
      const style = window.getComputedStyle(el);
      if (style.visibility === 'hidden' || style.display === 'none' || style.pointerEvents === 'none' || parseFloat(style.opacity) === 0) continue;
      const role = (el.getAttribute('role') || '').toLowerCase();
      const priority = (role === 'searchbox' || (el.type || '').toLowerCase() === 'search') ? 100 : 50;
      items.push({
        x: Math.round(cx),
        y: Math.round(cy),
        left: Math.round(left),
        top: Math.round(top),
        editable: true,
        href: '',
        priority
      });
    }
  };
  visit(document, 0, 0);
  return JSON.stringify({ items, scrollX: Math.round(window.scrollX), scrollY: Math.round(window.scrollY) });
})()
"#;

pub const LINKS_QUERY_JS: &str = r#"
(() => {
  /* __chrominal_links */
  const selector = 'a[href],button,[role="link"],[role="button"],summary';
  const els = [];
  const items = [];
  const seen = new Set();
  for (const el of document.querySelectorAll(selector)) {
    if (el.disabled || el.getAttribute('aria-disabled') === 'true') continue;
    if (el.closest && el.closest('[aria-hidden="true"]')) continue;
    const style = window.getComputedStyle(el);
    if (style.visibility === 'hidden' || style.display === 'none') continue;
    const rect = el.getBoundingClientRect();
    if (rect.width < 2 || rect.height < 2) continue;
    const aria = (el.getAttribute('aria-label') || '').replace(/\s+/g, ' ').trim();
    const imgAlt = (el.querySelector && el.querySelector('img[alt]') ? el.querySelector('img[alt]').getAttribute('alt') : '').replace(/\s+/g, ' ').trim();
    const titleAttr = (el.getAttribute('title') || '').replace(/\s+/g, ' ').trim();
    const inner = (el.innerText || '').replace(/\s+/g, ' ').trim();
    const name = inner || aria || titleAttr || imgAlt;
    const alt = [aria, imgAlt, titleAttr].find((s) => s && s !== name) || '';
    const href = el.href || '';
    if (!name && !href) continue;
    const title = (name || href).slice(0, 120);
    const key = title + '\0' + href;
    if (seen.has(key)) continue;
    seen.add(key);
    const inChrome = !!(el.closest && el.closest('header,nav,aside,footer,[role="navigation"],[role="banner"],[role="contentinfo"]'));
    const inMain = !inChrome && !!(el.closest && el.closest('main,article,[role="main"]'));
    const idx = els.length;
    els.push(el);
    items.push({ idx, title, href, alt, inMain });
    if (items.length >= 400) break;
  }
  window.__chrominal_links = els;
  items.sort((a, b) => (b.inMain ? 1 : 0) - (a.inMain ? 1 : 0));
  return JSON.stringify(items);
})()
"#;

#[derive(Debug, Clone)]
pub struct LinkEntry {
    pub idx: usize,
    pub title: String,
    pub href: String,
    pub alt: String,
}

pub fn parse_links_json(raw: &str) -> Vec<LinkEntry> {
    let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    arr.into_iter()
        .filter_map(|v| {
            let idx = v.get("idx")?.as_u64()? as usize;
            let title = v.get("title")?.as_str()?.to_string();
            let href = v
                .get("href")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            let alt = v
                .get("alt")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            Some(LinkEntry {
                idx,
                title,
                href,
                alt,
            })
        })
        .collect()
}

pub fn text_jump_query_js(query: &str) -> String {
    let escaped = serde_json::to_string(&query.to_lowercase()).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"
(() => {{
  const q = {escaped};
  if (!q || q.length < 1) return JSON.stringify({{ items: [], scrollX: 0, scrollY: 0 }});
  const vw = window.innerWidth || 800;
  const vh = window.innerHeight || 600;
  const root = document.getElementById('__chrominal_reader') || document.body || document.documentElement;
  if (!root) return JSON.stringify({{ items: [], scrollX: 0, scrollY: 0 }});
  const items = [];
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  let node;
  while ((node = walker.nextNode())) {{
    const text = node.nodeValue;
    if (!text || text.length < q.length) continue;
    const parent = node.parentElement;
    if (!parent) continue;
    const tag = parent.tagName;
    if (tag === 'SCRIPT' || tag === 'STYLE' || tag === 'NOSCRIPT' || tag === 'TEMPLATE') continue;
    const style = window.getComputedStyle(parent);
    if (style.display === 'none' || style.visibility === 'hidden' || parseFloat(style.opacity) === 0) continue;
    const lower = text.toLowerCase();
    let pos = 0;
    while ((pos = lower.indexOf(q, pos)) !== -1) {{
      if (pos === 0 || !/[a-z0-9]/.test(lower[pos - 1])) {{
        let end = pos + q.length;
        while (end < lower.length && /[a-z0-9_-]/.test(lower[end]) && end - pos < 32) end++;
        const word = lower.slice(pos, end);
        const range = document.createRange();
        range.setStart(node, pos);
        range.setEnd(node, Math.min(pos + q.length, text.length));
        const rects = range.getClientRects();
        if (rects.length > 0) {{
          const r = rects[0];
          if (r.width >= 2 && r.height >= 2 && r.left >= 0 && r.top >= 0 && r.left < vw && r.top < vh) {{
            const rx = Math.round(r.left + Math.min(r.width / 2, 4));
            const ry = Math.round(r.top + r.height / 2);
            if (!items.some((p) => Math.abs(p.x - rx) <= 6 && Math.abs(p.y - ry) <= 6)) {{
              const wr = document.createRange();
              wr.setStart(node, pos);
              wr.setEnd(node, Math.min(end, text.length));
              const wb = wr.getClientRects()[0] || r;
              const charW = word.length > 0 && wb.width > 0 ? wb.width / word.length : 8;
              const inMain = !!(parent.closest && parent.closest('main,article,[role="main"]'));
              const priority = inMain ? 100 : 0;
              items.push({{
                x: rx,
                y: ry,
                left: Math.round(wb.left),
                top: Math.round(wb.top),
                editable: false,
                href: '',
                priority,
                words: [{{ text: word, left: Math.round(wb.left), top: Math.round(wb.top), charW }}]
              }});
              if (items.length >= 250) break;
            }}
          }}
        }}
      }}
      pos += 1;
    }}
    if (items.length >= 250) break;
  }}
  return JSON.stringify({{ items, scrollX: Math.round(window.scrollX), scrollY: Math.round(window.scrollY) }});
}})()
"#
    )
}

const LINK_JUMP_SELECTOR: &str = r#"a[href],button,[role="button"],[role="link"],[role="tab"],[role="menuitem"],summary,input[type="submit"],input[type="button"],[onclick]"#;

pub const LINK_JUMP_CLEAR_HIGHLIGHT_JS: &str = r#"
(() => {
  const st = document.getElementById('__chrominal_link_hl_style');
  if (st) st.remove();
  for (const el of document.querySelectorAll('[data-chrominal-link-hl]')) {
    el.removeAttribute('data-chrominal-link-hl');
  }
})()
"#;

pub fn link_jump_highlight_js(filter: &str) -> String {
    let escaped = serde_json::to_string(&filter.to_lowercase()).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"
(() => {{
  const q = {escaped};
  for (const el of document.querySelectorAll('[data-chrominal-link-hl]')) {{
    el.removeAttribute('data-chrominal-link-hl');
  }}
  let st = document.getElementById('__chrominal_link_hl_style');
  if (!st) {{
    st = document.createElement('style');
    st.id = '__chrominal_link_hl_style';
    st.textContent = '[data-chrominal-link-hl="1"] {{ outline: 2px solid #f5cd41 !important; outline-offset: 1px !important; background-color: rgba(245, 205, 65, 0.22) !important; border-radius: 3px !important; }}';
    (document.head || document.documentElement).appendChild(st);
  }}
  const matchesWordStart = (lower, q) => {{
    if (!q) return true;
    let p = lower.indexOf(q);
    while (p !== -1) {{
      if (p === 0 || !/[a-z0-9]/.test(lower[p - 1])) return true;
      p = lower.indexOf(q, p + 1);
    }}
    return false;
  }};
  const vw = window.innerWidth || 800;
  const vh = window.innerHeight || 600;
  const root = document.getElementById('__chrominal_reader') || document.body || document.documentElement;
  if (!root) return;
  for (const el of root.querySelectorAll('{LINK_JUMP_SELECTOR}')) {{
    const style = window.getComputedStyle(el);
    if (style.display === 'none' || style.visibility === 'hidden' || parseFloat(style.opacity) === 0) continue;
    const r = el.getBoundingClientRect();
    if (r.width < 2 || r.height < 2) continue;
    if (r.right < 0 || r.bottom < 0 || r.left >= vw || r.top >= vh) continue;
    const visibleText = (
      el.innerText || (el.tagName === 'INPUT' ? el.value : '') || ''
    ).replace(/\s+/g, ' ').trim();
    if (!visibleText) continue;
    if (q && !matchesWordStart(visibleText.toLowerCase(), q)) continue;
    el.setAttribute('data-chrominal-link-hl', '1');
  }}
}})()
"#
    )
}

pub fn link_jump_query_js(query: &str) -> String {
    let escaped = serde_json::to_string(&query.to_lowercase()).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"
(() => {{
  /* __chrominal_link_jump */
  const q = {escaped};
  if (!q || q.length < 1) return JSON.stringify({{ items: [], scrollX: 0, scrollY: 0 }});
  const vw = window.innerWidth || 800;
  const vh = window.innerHeight || 600;
  const root = document.getElementById('__chrominal_reader') || document.body || document.documentElement;
  if (!root) return JSON.stringify({{ items: [], scrollX: 0, scrollY: 0 }});
  const items = [];
  for (const el of root.querySelectorAll('{LINK_JUMP_SELECTOR}')) {{
    const style = window.getComputedStyle(el);
    if (style.display === 'none' || style.visibility === 'hidden' || parseFloat(style.opacity) === 0) continue;
    const r = el.getBoundingClientRect();
    if (r.width < 2 || r.height < 2) continue;
    if (r.right < 0 || r.bottom < 0 || r.left >= vw || r.top >= vh) continue;
    const label = (
      el.innerText || (el.tagName === 'INPUT' ? el.value : '') || ''
    ).replace(/\s+/g, ' ').trim();
    if (!label) continue;
    const words = [];
    const seen = new Set();
    if (el.tagName === 'INPUT') {{
      const lower = label.toLowerCase();
      let pos = 0;
      const charW = lower.length > 0 ? Math.min(12, Math.max(5, r.width / lower.length)) : 8;
      while ((pos = lower.indexOf(q, pos)) !== -1) {{
        if (pos === 0 || !/[a-z0-9]/.test(lower[pos - 1])) {{
          const w = lower.slice(pos, pos + 32);
          if (!seen.has(w)) {{
            seen.add(w);
            words.push({{ text: w, left: Math.round(r.left + pos * charW), top: Math.round(r.top), charW }});
          }}
        }}
        pos += 1;
      }}
    }} else {{
      const tw = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
      let tn;
      while ((tn = tw.nextNode())) {{
        const raw = tn.nodeValue || '';
        if (raw.length < q.length) continue;
        const lower = raw.toLowerCase();
        let pos = 0;
        while ((pos = lower.indexOf(q, pos)) !== -1) {{
          if (pos === 0 || !/[a-z0-9]/.test(lower[pos - 1])) {{
            let end = pos + q.length;
            while (end < lower.length && /[a-z0-9_-]/.test(lower[end]) && end - pos < 32) end++;
            const w = lower.slice(pos, end);
            if (!seen.has(w)) {{
              const wr = document.createRange();
              wr.setStart(tn, pos);
              wr.setEnd(tn, Math.min(end, raw.length));
              const wb = wr.getClientRects()[0] || el.getClientRects()[0] || r;
              const charW = w.length > 0 && wb.width > 0 ? wb.width / w.length : 8;
              seen.add(w);
              words.push({{
                text: w,
                left: Math.round(wb.left),
                top: Math.round(wb.top),
                cx: Math.round(Math.max(0, Math.min(vw - 1, wb.left + wb.width / 2))),
                cy: Math.round(Math.max(0, Math.min(vh - 1, wb.top + wb.height / 2))),
                charW
              }});
            }}
          }}
          pos += 1;
        }}
      }}
    }}
    if (words.length === 0) continue;
    const firstRect = el.getClientRects()[0] || r;
    const rx = words[0].cx !== undefined
      ? words[0].cx
      : Math.round(Math.max(0, Math.min(vw - 1, firstRect.left + firstRect.width / 2)));
    const ry = words[0].cy !== undefined
      ? words[0].cy
      : Math.round(Math.max(0, Math.min(vh - 1, firstRect.top + firstRect.height / 2)));
    if (items.some((p) => Math.abs(p.x - rx) <= 6 && Math.abs(p.y - ry) <= 6)) continue;
    const link = el.tagName === 'A' ? el : (el.closest ? el.closest('a[href]') : null);
    const href = link && link.href ? String(link.href) : '';
    const inMain = !!(el.closest && el.closest('main,article,[role="main"]'));
    const startsLabel = label.toLowerCase().startsWith(q);
    const priority = (inMain ? 100 : 0) + (startsLabel ? 30 : 0);
    items.push({{
      x: rx,
      y: ry,
      left: words[0].left,
      top: words[0].top,
      editable: false,
      href,
      priority,
      words
    }});
    if (items.length >= 250) break;
  }}
  return JSON.stringify({{ items, scrollX: Math.round(window.scrollX), scrollY: Math.round(window.scrollY) }});
}})()
"#
    )
}

pub const OUTLINE_QUERY_JS: &str = r#"
(() => {
  /* __chrominal_outline */
  const selector = 'h1,h2,h3,h4,main,nav,aside,[role="main"],[role="navigation"],[role="search"],[role="complementary"]';
  const els = [];
  const items = [];
  const firstParagraphAfter = (el, isHeading) => {
    if (!isHeading) {
      const p = el.querySelector && el.querySelector('p,li,blockquote');
      const txt = p ? (p.innerText || '').replace(/\s+/g, ' ').trim() : '';
      return txt.slice(0, 480);
    }
    let cur = el.nextElementSibling;
    let steps = 0;
    while (cur && steps < 6) {
      const t = (cur.tagName || '').toUpperCase();
      if (t === 'H1' || t === 'H2' || t === 'H3' || t === 'H4') break;
      const p = t === 'P' ? cur : (cur.querySelector && cur.querySelector('p'));
      const txt = ((p || cur).innerText || '').replace(/\s+/g, ' ').trim();
      if (txt.length >= 20) return txt.slice(0, 480);
      cur = cur.nextElementSibling;
      steps++;
    }
    if (el.parentElement) {
      let pcur = el.parentElement.nextElementSibling;
      let psteps = 0;
      while (pcur && psteps < 3) {
        const p = pcur.tagName === 'P' ? pcur : (pcur.querySelector && pcur.querySelector('p'));
        const txt = ((p || pcur).innerText || '').replace(/\s+/g, ' ').trim();
        if (txt.length >= 20) return txt.slice(0, 480);
        pcur = pcur.nextElementSibling;
        psteps++;
      }
    }
    return '';
  };
  for (const el of document.querySelectorAll(selector)) {
    if (el.closest && el.closest('[aria-hidden="true"]')) continue;
    const style = window.getComputedStyle(el);
    if (style.display === 'none' || style.visibility === 'hidden') continue;
    const rect = el.getBoundingClientRect();
    if (rect.width < 2 || rect.height < 2) continue;
    const tag = (el.tagName || '').toUpperCase();
    const isHeading = tag === 'H1' || tag === 'H2' || tag === 'H3' || tag === 'H4';
    let title = '';
    let subtitle = '';
    if (isHeading) {
      const txt = (el.innerText || '').replace(/\s+/g, ' ').trim();
      if (!txt) continue;
      const indent = '  '.repeat(parseInt(tag[1], 10) - 1);
      title = `${indent}${tag}  ${txt}`.slice(0, 120);
      subtitle = el.id ? `#${el.id}` : tag;
    } else {
      const role = (el.getAttribute('role') || tag.toLowerCase()).toLowerCase();
      const label = (el.getAttribute('aria-label') || '').replace(/\s+/g, ' ').trim();
      title = label ? `[${role}] ${label}` : `[${role}]`;
      subtitle = 'landmark';
    }
    const preview = firstParagraphAfter(el, isHeading);
    const idx = els.length;
    els.push(el);
    items.push({ idx, title, subtitle, preview });
    if (items.length >= 250) break;
  }
  window.__chrominal_outline = els;
  return JSON.stringify(items);
})()
"#;

#[derive(Debug, Clone)]
pub struct OutlineEntry {
    pub idx: usize,
    pub title: String,
    pub subtitle: String,
    pub preview: String,
}

pub fn parse_outline_json(raw: &str) -> Vec<OutlineEntry> {
    let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    arr.into_iter()
        .filter_map(|v| {
            let idx = v.get("idx")?.as_u64()? as usize;
            let title = v.get("title")?.as_str()?.to_string();
            let subtitle = v
                .get("subtitle")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            let preview = v
                .get("preview")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            Some(OutlineEntry {
                idx,
                title,
                subtitle,
                preview,
            })
        })
        .collect()
}

pub fn jump_heading_js(backward: bool) -> String {
    let dir = if backward { "true" } else { "false" };
    format!(
        r#"
(() => {{
  const backward = {dir};
  const sy = window.scrollY;
  const ys = [];
  for (const el of document.querySelectorAll('h1,h2,h3,h4')) {{
    const style = window.getComputedStyle(el);
    if (style.display === 'none' || style.visibility === 'hidden') continue;
    const r = el.getBoundingClientRect();
    if (r.width < 2 || r.height < 2) continue;
    ys.push(Math.round(r.top + sy));
  }}
  ys.sort((a, b) => a - b);
  let target = null;
  if (backward) {{
    for (let i = ys.length - 1; i >= 0; i--) {{
      if (ys[i] < sy - 24) {{ target = ys[i]; break; }}
    }}
  }} else {{
    for (let i = 0; i < ys.length; i++) {{
      if (ys[i] > sy + 24) {{ target = ys[i]; break; }}
    }}
  }}
    if (target !== null) {{
      window.scrollTo({{ top: Math.max(0, target - 16), behavior: 'instant' }});
    }}
}})()
"#
    )
}

pub fn search_page_js(query: &str) -> String {
    let escaped = serde_json::to_string(&query.to_lowercase()).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"
(() => {{
  /* __chrominal_search_page */
  const q = {escaped};
  if (!q) return '[]';
  const blockSel = 'p,li,dd,dt,blockquote,h1,h2,h3,h4,h5,h6,pre,td,th,figcaption,summary,article,section';
  const reader = document.getElementById('__chrominal_reader');
  const root = reader || document.body || document.documentElement;
  if (!root) return '[]';
  const headings = [];
  for (const h of root.querySelectorAll('h1,h2,h3,h4')) {{
    const t = (h.innerText || '').replace(/\s+/g, ' ').trim();
    if (t) headings.push({{ el: h, label: h.tagName.toUpperCase() + '  ' + t.slice(0, 90) }});
  }}
  const nearestHeading = (node) => {{
    let best = '';
    for (let i = headings.length - 1; i >= 0; i--) {{
      const rel = headings[i].el.compareDocumentPosition(node);
      if ((rel & Node.DOCUMENT_POSITION_FOLLOWING) || (rel & Node.DOCUMENT_POSITION_CONTAINED_BY)) {{
        best = headings[i].label;
        break;
      }}
    }}
    return best;
  }};
  const docH = reader
    ? Math.max(1, reader.scrollHeight)
    : Math.max(
        1,
        document.documentElement ? document.documentElement.scrollHeight : 1,
        document.body ? document.body.scrollHeight : 1
      );
  const sy = reader ? reader.scrollTop : (window.scrollY || 0);
  const topOffset = reader ? reader.getBoundingClientRect().top : 0;
  const nodes = [];
  const out = [];
  const byBlock = new Map();
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  let node;
  while ((node = walker.nextNode())) {{
    const raw = node.nodeValue || '';
    if (raw.length < q.length) continue;
    const lower = raw.toLowerCase();
    let pos = lower.indexOf(q);
    if (pos === -1) continue;
    const parent = node.parentElement;
    if (!parent) continue;
    const tag = (parent.tagName || '').toUpperCase();
    if (tag === 'SCRIPT' || tag === 'STYLE' || tag === 'NOSCRIPT' || tag === 'TEMPLATE') continue;
    if (parent.closest && parent.closest('[aria-hidden="true"]')) continue;
    const style = window.getComputedStyle(parent);
    if (style.display === 'none' || style.visibility === 'hidden' || parseFloat(style.opacity) === 0) continue;
    const prect = parent.getBoundingClientRect();
    if (prect.width < 1 || prect.height < 1) continue;

    const block = (parent.closest && parent.closest(blockSel)) || parent;
    const existing = byBlock.get(block);
    if (existing) {{
      let c = 0;
      while (pos !== -1) {{
        c++;
        pos = lower.indexOf(q, pos + q.length);
      }}
      existing.count += c;
      continue;
    }}
    if (out.length >= 200) break;

    const fullPara = (block.innerText || raw).replace(/\s+/g, ' ').trim();
    const heading = nearestHeading(node);
    const nodeIdx = nodes.length;
    nodes.push(node);

    let ws = pos;
    while (ws > 0 && !/[\s()[\]{{}},;"']/.test(raw[ws - 1])) ws--;
    let we = pos + q.length;
    while (we < raw.length && !/[\s()[\]{{}},;"']/.test(raw[we])) we++;
    const word = (raw.slice(ws, we).trim() || q).slice(0, 60);

    let pct = Math.min(100, Math.max(0, Math.round((((prect.top - topOffset) + sy) / docH) * 100)));
    try {{
      const r = document.createRange();
      r.setStart(node, pos);
      r.setEnd(node, Math.min(pos + q.length, raw.length));
      const b = r.getBoundingClientRect();
      if (b && (b.width > 0 || b.height > 0)) {{
        pct = Math.min(100, Math.max(0, Math.round((((b.top - topOffset) + sy) / docH) * 100)));
      }}
    }} catch (_) {{}}

    let para = fullPara;
    if (para.length > 520) {{
      const idxInPara = para.toLowerCase().indexOf(word.toLowerCase());
      const start = idxInPara > 140 ? idxInPara - 140 : 0;
      para = (start > 0 ? '…' : '') + para.slice(start, start + 520) + (start + 520 < para.length ? '…' : '');
    }}

    let count = 0;
    let scan = pos;
    while (scan !== -1) {{
      count++;
      scan = lower.indexOf(q, scan + q.length);
    }}

    const entry = {{
      idx: nodeIdx,
      utf16Start: pos,
      utf16Len: q.length,
      word,
      pct,
      heading,
      para,
      count
    }};
    byBlock.set(block, entry);
    out.push(entry);
  }}
  window.__chrominal_search_nodes = nodes;
  return JSON.stringify(out);
}})()
"#
    )
}

#[derive(Debug, Clone)]
pub struct SearchMatch {
    pub node_idx: usize,
    pub utf16_start: usize,
    pub utf16_len: usize,
    pub word: String,
    pub pct: u8,
    pub heading: String,
    pub para: String,
    pub count: usize,
}

pub fn parse_search_matches_json(raw: &str) -> Vec<SearchMatch> {
    let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    arr.into_iter()
        .filter_map(|v| {
            let node_idx = v.get("idx")?.as_u64()? as usize;
            let utf16_start = v.get("utf16Start")?.as_u64()? as usize;
            let utf16_len = v.get("utf16Len")?.as_u64()? as usize;
            let word = v.get("word")?.as_str()?.to_string();
            let pct = v.get("pct").and_then(|n| n.as_u64()).unwrap_or(0).min(100) as u8;
            let heading = v
                .get("heading")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            let para = v.get("para")?.as_str()?.to_string();
            let count = v.get("count").and_then(|n| n.as_u64()).unwrap_or(1).max(1) as usize;
            Some(SearchMatch {
                node_idx,
                utf16_start,
                utf16_len,
                word,
                pct,
                heading,
                para,
                count,
            })
        })
        .collect()
}

pub fn search_jump_js(node_idx: usize, utf16_start: usize, utf16_len: usize) -> String {
    format!(
        r#"
(() => {{
  const node = (window.__chrominal_search_nodes || [])[{node_idx}];
  if (!node || !node.nodeValue) return;
  const maxLen = node.nodeValue.length;
  const s = Math.min({utf16_start}, maxLen);
  const e = Math.min(s + {utf16_len}, maxLen);
  const range = document.createRange();
  range.setStart(node, s);
  range.setEnd(node, e);
  const sel = window.getSelection();
  if (sel) {{
    sel.removeAllRanges();
    sel.addRange(range);
  }}
  const rects = range.getClientRects();
  const r = rects.length > 0 ? rects[0] : range.getBoundingClientRect();
  const reader = document.getElementById('__chrominal_reader');
  if (reader && reader.contains(node)) {{
    if (r && (r.width > 0 || r.height > 0)) {{
      const rr = reader.getBoundingClientRect();
      reader.scrollBy({{ top: Math.round(r.top - rr.top - rr.height / 2), behavior: 'instant' }});
    }} else if (node.parentElement) {{
      node.parentElement.scrollIntoView({{ block: 'center', behavior: 'instant' }});
    }}
  }} else if (r && (r.width > 0 || r.height > 0)) {{
    window.scrollBy({{ top: Math.round(r.top - window.innerHeight / 2), behavior: 'instant' }});
  }} else if (node.parentElement) {{
    node.parentElement.scrollIntoView({{ block: 'center', behavior: 'instant' }});
  }}
}})()
"#
    )
}

pub fn search_next_js(query: &str, backward: bool) -> String {
    let escaped_raw = serde_json::to_string(query).unwrap_or_else(|_| "\"\"".into());
    let escaped_lower =
        serde_json::to_string(&query.to_lowercase()).unwrap_or_else(|_| "\"\"".into());
    let dir = if backward { "true" } else { "false" };
    format!(
        r#"
(() => {{
  const reader = document.getElementById('__chrominal_reader');
  if (!reader) {{
    window.find({escaped_raw}, false, {dir}, true);
    return;
  }}
  const q = {escaped_lower};
  if (!q) return;
  const matches = [];
  const walker = document.createTreeWalker(reader, NodeFilter.SHOW_TEXT);
  let node;
  while ((node = walker.nextNode())) {{
    const raw = node.nodeValue || '';
    if (raw.length < q.length) continue;
    const parent = node.parentElement;
    if (!parent) continue;
    const tag = (parent.tagName || '').toUpperCase();
    if (tag === 'SCRIPT' || tag === 'STYLE' || tag === 'NOSCRIPT' || tag === 'TEMPLATE') continue;
    const lower = raw.toLowerCase();
    let pos = lower.indexOf(q);
    while (pos !== -1) {{
      matches.push({{ node, start: pos, end: pos + q.length }});
      pos = lower.indexOf(q, pos + q.length);
    }}
  }}
  if (matches.length === 0) return;
  const sel = window.getSelection();
  let curRange = null;
  if (sel && sel.rangeCount > 0) {{
    const r = sel.getRangeAt(0);
    if (reader.contains(r.startContainer)) curRange = r;
  }}
  const backward = {dir};
  let targetIdx = backward ? matches.length - 1 : 0;
  if (curRange) {{
    if (backward) {{
      for (let i = matches.length - 1; i >= 0; i--) {{
        const m = matches[i];
        const mr = document.createRange();
        mr.setStart(m.node, m.start);
        mr.setEnd(m.node, m.end);
        if (mr.compareBoundaryPoints(Range.START_TO_START, curRange) < 0) {{
          targetIdx = i;
          break;
        }}
      }}
    }} else {{
      for (let i = 0; i < matches.length; i++) {{
        const m = matches[i];
        const mr = document.createRange();
        mr.setStart(m.node, m.start);
        mr.setEnd(m.node, m.end);
        if (mr.compareBoundaryPoints(Range.START_TO_START, curRange) > 0) {{
          targetIdx = i;
          break;
        }}
      }}
    }}
  }}
  const chosen = matches[targetIdx];
  const range = document.createRange();
  range.setStart(chosen.node, chosen.start);
  range.setEnd(chosen.node, chosen.end);
  if (sel) {{
    sel.removeAllRanges();
    sel.addRange(range);
  }}
  const rects = range.getClientRects();
  const r = rects.length > 0 ? rects[0] : range.getBoundingClientRect();
  if (r && (r.width > 0 || r.height > 0)) {{
    const rr = reader.getBoundingClientRect();
    reader.scrollBy({{ top: Math.round(r.top - rr.top - rr.height / 2), behavior: 'instant' }});
  }} else if (chosen.node.parentElement) {{
    chosen.node.parentElement.scrollIntoView({{ block: 'center', behavior: 'instant' }});
  }}
}})()
"#
    )
}

#[derive(Debug, Clone)]
pub struct HintTarget {
    pub label: String,
    pub x: i32,
    pub y: i32,
    pub left: i32,
    pub top: i32,
    pub editable: bool,
    pub href: String,
    pub priority: i32,
    pub col: u16,
    pub row: u16,
    pub visible: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct GridMetrics {
    pub cell_w: u16,
    pub cell_h: u16,
    pub row_offset: u16,
    pub cols: u16,
    pub rows: u16,
    pub scale: f64,
}

#[derive(Debug, Clone)]
pub struct HintSession {
    pub targets: Vec<HintTarget>,
    pub typed: String,
    pub new_tab: bool,
    pub yank: bool,
    pub scroll_x: i32,
    pub scroll_y: i32,
    grid: GridMetrics,
}

impl HintSession {
    pub fn from_json(raw: &str, new_tab: bool, yank: bool, grid: GridMetrics) -> Option<Self> {
        let val: Value = serde_json::from_str(raw).ok()?;
        let scroll_x = val.get("scrollX").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let scroll_y = val.get("scrollY").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let arr = val.get("items")?.as_array()?;
        if arr.is_empty() {
            return None;
        }
        let mut targets = Vec::with_capacity(arr.len());
        for item in arr {
            targets.push(HintTarget {
                label: String::new(),
                x: item.get("x").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                y: item.get("y").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                left: item.get("left").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                top: item.get("top").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                editable: item
                    .get("editable")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                href: item
                    .get("href")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                priority: item.get("priority").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                col: 0,
                row: 0,
                visible: true,
            });
        }
        // Highest semantic priority gets the shortest home-row labels first.
        targets.sort_by_key(|t| (-t.priority, t.top, t.left, t.y, t.x));
        let labels = generate_labels(targets.len());
        for (t, label) in targets.iter_mut().zip(labels) {
            t.label = label;
        }
        assign_cells(&mut targets, grid);
        Some(Self {
            targets,
            typed: String::new(),
            new_tab,
            yank,
            scroll_x,
            scroll_y,
            grid,
        })
    }

    pub fn matching(&self) -> Vec<&HintTarget> {
        self.targets
            .iter()
            .filter(|t| t.label.starts_with(&self.typed))
            .collect()
    }

    /// Pushes a hint character. Returns `Some(target)` if a unique match is activated.
    pub fn push_char(&mut self, ch: char) -> Option<HintTarget> {
        let lower = ch.to_ascii_lowercase();
        if !HINT_ALPHABET.contains(&lower) {
            return None;
        }
        self.typed.push(lower);
        let matches: Vec<&HintTarget> = self.matching();
        if matches.len() == 1 && matches[0].label == self.typed {
            return Some(matches[0].clone());
        }
        if matches.is_empty() {
            self.typed.pop();
        } else {
            self.relayout();
        }
        None
    }

    pub fn backspace(&mut self) {
        self.typed.pop();
        self.relayout();
    }

    fn relayout(&mut self) {
        let mut active: Vec<usize> = Vec::new();
        for (i, t) in self.targets.iter_mut().enumerate() {
            if t.label.starts_with(&self.typed) {
                active.push(i);
            } else {
                t.visible = false;
            }
        }
        assign_cells_subset(&mut self.targets, &active, self.grid);
    }
}

/// Generates `count` prefix-free labels from `HINT_ALPHABET`.
/// When `k < count <= k * k`, reserves only as many 2-char prefix letters as needed
/// so the highest-priority targets receive 1-char home-row keys.
pub fn generate_labels(count: usize) -> Vec<String> {
    if count == 0 {
        return Vec::new();
    }
    let k = HINT_ALPHABET.len();
    if count <= k {
        return HINT_ALPHABET[..count]
            .iter()
            .map(|c| c.to_string())
            .collect();
    }
    if count <= k * k {
        // Reserve `prefixes` letters from the end of HINT_ALPHABET for 2-char codes,
        // keeping `singles = k - prefixes` home-row letters as 1-char codes.
        let prefixes = (count - k).div_ceil(k - 1).min(k);
        let singles = k - prefixes;
        let mut labels = Vec::with_capacity(count);
        for &c in &HINT_ALPHABET[..singles] {
            labels.push(c.to_string());
        }
        'outer: for &p in &HINT_ALPHABET[singles..] {
            for &s in HINT_ALPHABET {
                if labels.len() >= count {
                    break 'outer;
                }
                let mut code = String::with_capacity(2);
                code.push(p);
                code.push(s);
                labels.push(code);
            }
        }
        return labels;
    }
    let mut len = 3usize;
    let mut cap = k * k * k;
    while cap < count {
        len += 1;
        cap *= k;
    }
    let mut labels = Vec::with_capacity(count);
    for idx in 0..count {
        let mut n = idx;
        let mut chars = vec!['a'; len];
        for pos in (0..len).rev() {
            chars[pos] = HINT_ALPHABET[n % k];
            n /= k;
        }
        labels.push(chars.into_iter().collect());
    }
    labels
}

pub fn assign_cells(targets: &mut [HintTarget], grid: GridMetrics) {
    let all: Vec<usize> = (0..targets.len()).collect();
    assign_cells_subset(targets, &all, grid);
}

fn assign_cells_subset(targets: &mut [HintTarget], indices: &[usize], grid: GridMetrics) {
    let cw = grid.cell_w.max(1) as f64;
    let ch = grid.cell_h.max(1) as f64;
    let max_row = grid.rows.saturating_sub(2).max(grid.row_offset);
    let mut occupied: HashSet<(u16, u16)> = HashSet::new();

    for &idx in indices {
        let t = &mut targets[idx];
        let label_w = t.label.len() as u16;
        if label_w == 0 || label_w > grid.cols {
            t.visible = false;
            continue;
        }
        let max_col = grid.cols.saturating_sub(label_w);
        let base_col = (((t.left as f64) * grid.scale / cw).floor().max(0.0) as u16).min(max_col);
        let base_row = (grid.row_offset
            + ((t.top as f64) * grid.scale / ch).floor().max(0.0) as u16)
            .min(max_row);

        if let Some((col, row)) = find_free_slot(
            base_col, base_row, label_w, max_col, max_row, grid, &occupied,
        ) {
            for dx in 0..label_w {
                occupied.insert((col + dx, row));
            }
            t.col = col;
            t.row = row;
            t.visible = true;
        } else {
            t.visible = false;
        }
    }
}

fn span_fits(
    col: u16,
    row: u16,
    label_w: u16,
    max_col: u16,
    max_row: u16,
    grid: GridMetrics,
    occupied: &HashSet<(u16, u16)>,
) -> bool {
    if col > max_col || row < grid.row_offset || row > max_row {
        return false;
    }
    let lo = col.saturating_sub(1);
    let hi = (col + label_w).min(grid.cols.saturating_sub(1));
    for c in lo..=hi {
        if occupied.contains(&(c, row)) {
            return false;
        }
    }
    true
}

fn find_free_slot(
    base_col: u16,
    base_row: u16,
    label_w: u16,
    max_col: u16,
    max_row: u16,
    grid: GridMetrics,
    occupied: &HashSet<(u16, u16)>,
) -> Option<(u16, u16)> {
    const MAX_RADIUS: i32 = 4;
    let try_offset = |dc: i32, dr: i32| -> Option<(u16, u16)> {
        let c = base_col as i32 + dc;
        let r = base_row as i32 + dr;
        if c < 0 || r < grid.row_offset as i32 {
            return None;
        }
        let (cu, ru) = (c as u16, r as u16);
        if span_fits(cu, ru, label_w, max_col, max_row, grid, occupied) {
            Some((cu, ru))
        } else {
            None
        }
    };

    if let Some(pos) = try_offset(0, 0) {
        return Some(pos);
    }
    for radius in 1..=MAX_RADIUS {
        // Prefer same row first (right, then left).
        if let Some(pos) = try_offset(radius, 0).or_else(|| try_offset(-radius, 0)) {
            return Some(pos);
        }
        // Then rows above/below along this Chebyshev ring.
        for dr in [radius, -radius] {
            if let Some(pos) = try_offset(0, dr) {
                return Some(pos);
            }
            for step in 1..=radius {
                if let Some(pos) = try_offset(step, dr).or_else(|| try_offset(-step, dr)) {
                    return Some(pos);
                }
            }
        }
        // Remaining side cells on the ring.
        for dr_step in 1..radius {
            for dr in [dr_step, -dr_step] {
                if let Some(pos) = try_offset(radius, dr).or_else(|| try_offset(-radius, dr)) {
                    return Some(pos);
                }
            }
        }
    }
    None
}

/// All 26 lowercase letters ordered home-row first for conflict-free 1-char jump hints.
const JUMP_HINT_KEYS: &[char] = &[
    's', 'a', 'd', 'f', 'j', 'k', 'l', 'g', 'h', 'e', 'w', 'c', 'm', 'p', 'r', 'u', 'i', 'o', 'q',
    't', 'v', 'b', 'n', 'y', 'x', 'z',
];

#[derive(Debug, Clone)]
pub struct JumpWord {
    pub text: String,
    pub left: i32,
    pub top: i32,
    pub char_w: f64,
}

#[derive(Debug, Clone)]
pub struct JumpCandidate {
    pub target: HintTarget,
    pub words: Vec<JumpWord>,
}

#[derive(Debug)]
pub enum JumpMatchResult {
    NoMatches,
    Single(HintTarget),
    Hints(HintSession),
    TooMany,
}

pub fn parse_jump_candidates_json(raw: &str) -> (Vec<JumpCandidate>, i32, i32) {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return (Vec::new(), 0, 0);
    };
    let scroll_x = val.get("scrollX").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
    let scroll_y = val.get("scrollY").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
    let Some(arr) = val.get("items").and_then(|v| v.as_array()) else {
        return (Vec::new(), scroll_x, scroll_y);
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(x) = item.get("x").and_then(|v| v.as_i64()) else {
            continue;
        };
        let Some(y) = item.get("y").and_then(|v| v.as_i64()) else {
            continue;
        };
        let left = item.get("left").and_then(|v| v.as_i64()).unwrap_or(x) as i32;
        let top = item.get("top").and_then(|v| v.as_i64()).unwrap_or(y) as i32;
        let editable = item
            .get("editable")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let href = item
            .get("href")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let priority = item.get("priority").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let words: Vec<JumpWord> = item
            .get("words")
            .and_then(|v| v.as_array())
            .map(|ws| {
                ws.iter()
                    .filter_map(|w| {
                        if let Some(s) = w.as_str() {
                            return Some(JumpWord {
                                text: s.to_lowercase(),
                                left,
                                top,
                                char_w: 8.0,
                            });
                        }
                        let text = w.get("text")?.as_str()?.to_lowercase();
                        let wl = w
                            .get("left")
                            .and_then(|n| n.as_i64())
                            .unwrap_or(left as i64) as i32;
                        let wt = w.get("top").and_then(|n| n.as_i64()).unwrap_or(top as i64) as i32;
                        let char_w = w
                            .get("charW")
                            .and_then(|n| n.as_f64())
                            .filter(|&cw| cw.is_finite() && cw > 0.0)
                            .unwrap_or(8.0);
                        Some(JumpWord {
                            text,
                            left: wl,
                            top: wt,
                            char_w,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if words.is_empty() {
            continue;
        }
        out.push(JumpCandidate {
            target: HintTarget {
                label: String::new(),
                x: x as i32,
                y: y as i32,
                left,
                top,
                editable,
                href,
                priority,
                col: 0,
                row: 0,
                visible: false,
            },
            words,
        });
    }
    (out, scroll_x, scroll_y)
}

pub fn compute_jump_hints(
    candidates: &[JumpCandidate],
    query: &str,
    scroll_x: i32,
    scroll_y: i32,
    grid: GridMetrics,
) -> JumpMatchResult {
    let q = query.to_lowercase();
    if q.is_empty() {
        return JumpMatchResult::TooMany;
    }
    let mut matching: Vec<&JumpCandidate> = candidates
        .iter()
        .filter(|c| c.words.iter().any(|w| w.text.starts_with(&q)))
        .collect();
    if matching.is_empty() {
        return JumpMatchResult::NoMatches;
    }
    if matching.len() == 1 {
        return JumpMatchResult::Single(matching[0].target.clone());
    }

    let mut successors: HashSet<char> = HashSet::new();
    for c in &matching {
        for w in &c.words {
            if let Some(rest) = w.text.strip_prefix(&q) {
                if let Some(next_ch) = rest.chars().next() {
                    successors.insert(next_ch.to_ascii_lowercase());
                }
            }
        }
    }
    let available: Vec<char> = JUMP_HINT_KEYS
        .iter()
        .copied()
        .filter(|ch| !successors.contains(ch))
        .collect();

    if matching.len() > available.len() {
        return JumpMatchResult::TooMany;
    }

    let q_chars = q.chars().count() as f64;
    matching.sort_by_key(|a| std::cmp::Reverse(a.target.priority));
    let mut targets: Vec<HintTarget> = matching
        .into_iter()
        .zip(available)
        .map(|(c, key)| {
            let mut t = c.target.clone();
            if let Some(w) = c.words.iter().find(|w| w.text.starts_with(&q)) {
                t.left = w.left + (q_chars * w.char_w).round() as i32;
                t.top = w.top;
            }
            t.label = key.to_string();
            t
        })
        .collect();
    assign_cells(&mut targets, grid);
    JumpMatchResult::Hints(HintSession {
        targets,
        typed: String::new(),
        new_tab: false,
        yank: false,
        scroll_x,
        scroll_y,
        grid,
    })
}

pub fn render_hints(frame: &mut Frame, area: Rect, session: &HintSession) {
    let pill_bg = Color::Rgb(245, 205, 50);
    let matched_fg = Color::Rgb(120, 100, 30);
    let active_fg = Color::Rgb(15, 15, 20);

    for t in session.matching() {
        if !t.visible {
            continue;
        }
        let w = t.label.len() as u16;
        if t.row >= area.height || t.col + w > area.width {
            continue;
        }
        let rect = Rect::new(t.col, t.row, w, 1);
        let matched_len = session.typed.len().min(t.label.len());
        let (prefix, rest) = t.label.split_at(matched_len);
        let line = Line::from(vec![
            Span::styled(
                prefix.to_ascii_uppercase(),
                Style::default()
                    .fg(matched_fg)
                    .bg(pill_bg)
                    .add_modifier(Modifier::DIM),
            ),
            Span::styled(
                rest.to_ascii_uppercase(),
                Style::default()
                    .fg(active_fg)
                    .bg(pill_bg)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        frame.render_widget(Paragraph::new(line), rect);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_prefix_free_codes_up_to_200() {
        for count in [0, 1, 5, 14, 15, 50, 150, 196, 197, 200] {
            let labels = generate_labels(count);
            assert_eq!(labels.len(), count);
            if count == 50 {
                // Top-priority items get 1-char home-row labels.
                assert_eq!(labels[0].len(), 1);
                assert!(labels.iter().all(|l| l.len() <= 2));
            }
            if count == 150 {
                assert!(labels.iter().all(|l| l.len() <= 2));
            }
            for i in 0..labels.len() {
                for j in 0..labels.len() {
                    if i != j {
                        assert!(
                            !labels[j].starts_with(&labels[i]),
                            "label {} is prefix of {} for count={count}",
                            labels[i],
                            labels[j]
                        );
                    }
                }
            }
        }
    }

    fn mk_target(label: &str, left: i32, top: i32) -> HintTarget {
        HintTarget {
            label: label.into(),
            x: left + 4,
            y: top + 4,
            left,
            top,
            editable: false,
            href: String::new(),
            priority: 0,
            col: 0,
            row: 0,
            visible: true,
        }
    }

    #[test]
    fn nudges_colliding_hint_cells_with_horizontal_gap() {
        let grid = GridMetrics {
            cell_w: 8,
            cell_h: 16,
            row_offset: 1,
            cols: 80,
            rows: 24,
            scale: 1.0,
        };
        // Two targets at identical position: must not overlap or touch on the same row.
        let mut targets = vec![mk_target("sa", 80, 16), mk_target("sd", 80, 16)];
        assign_cells(&mut targets, grid);
        assert!(targets[0].visible && targets[1].visible);
        if targets[0].row == targets[1].row {
            let gap = targets[1].col.abs_diff(targets[0].col);
            assert!(
                gap >= 3,
                "expected >=1 empty cell between 2-char pills, got {targets:?}"
            );
        }

        // Second target starting 1 cell left of first pill must not partially overlap it.
        let mut overlap = vec![mk_target("sa", 80, 16), mk_target("sd", 72, 16)];
        assign_cells(&mut overlap, grid);
        assert!(overlap[0].visible && overlap[1].visible);
        if overlap[0].row == overlap[1].row {
            let a0 = overlap[0].col;
            let a1 = a0 + 2;
            let b0 = overlap[1].col;
            let b1 = b0 + 2;
            assert!(
                b1 < a0 || a1 < b0,
                "pills touched or overlapped: {overlap:?}"
            );
        }
    }

    #[test]
    fn hidden_dense_hint_reappears_when_filtered() {
        let grid = GridMetrics {
            cell_w: 8,
            cell_h: 16,
            row_offset: 1,
            cols: 6,
            rows: 3,
            scale: 1.0,
        };
        // Only 1 usable row (row 1) of width 6 -> fits at most 2 two-char pills with 1-cell gap.
        let raw = serde_json::json!({
            "items": [
                { "x": 4, "y": 4, "left": 0, "top": 0, "editable": false, "href": "" },
                { "x": 4, "y": 4, "left": 0, "top": 0, "editable": false, "href": "" },
                { "x": 4, "y": 4, "left": 0, "top": 0, "editable": false, "href": "" }
            ],
            "scrollX": 0,
            "scrollY": 0
        })
        .to_string();
        let mut sess = HintSession::from_json(&raw, false, false, grid).unwrap();
        // Assign 2-char labels: width 6 fits at most 2 two-char pills with a 1-cell gap.
        sess.targets[0].label = "sa".into();
        sess.targets[1].label = "sd".into();
        sess.targets[2].label = "da".into();
        sess.targets.push(mk_target("ds", 0, 0));
        sess.relayout();
        assert_eq!(sess.targets.iter().filter(|t| t.visible).count(), 2);
        assert!(!sess.targets[2].visible);

        assert!(sess.push_char('d').is_none());
        assert!(
            sess.targets[2].visible,
            "filtered target should become visible"
        );
    }

    #[test]
    fn parses_search_match_counts_and_scopes_reader_overlay() {
        let raw = serde_json::json!([
            {
                "idx": 0,
                "utf16Start": 4,
                "utf16Len": 4,
                "word": "rust",
                "pct": 12,
                "heading": "H2  Intro",
                "para": "rust and rust again",
                "count": 2
            },
            {
                "idx": 1,
                "utf16Start": 0,
                "utf16Len": 4,
                "word": "rust",
                "pct": 55,
                "heading": "",
                "para": "rust once"
            }
        ])
        .to_string();
        let parsed = parse_search_matches_json(&raw);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].count, 2);
        assert_eq!(parsed[1].count, 1);

        let page_js = search_page_js("rust");
        assert!(page_js.contains("__chrominal_reader"));
        assert!(page_js.contains("byBlock"));

        let jump_js = search_jump_js(0, 4, 4);
        assert!(jump_js.contains("__chrominal_reader"));
        assert!(jump_js.contains("reader.scrollBy"));

        let next_js = search_next_js("rust", false);
        assert!(next_js.contains("__chrominal_reader"));
        assert!(next_js.contains("reader.scrollBy"));
    }

    #[test]
    fn incremental_jump_excludes_successor_chars_and_activates_on_single_match() {
        let grid = GridMetrics {
            cell_w: 8,
            cell_h: 16,
            row_offset: 1,
            cols: 80,
            rows: 30,
            scale: 1.0,
        };
        let raw = serde_json::json!({
            "items": [
                { "x": 20, "y": 20, "left": 20, "top": 20, "priority": 100, "words": ["team"] },
                { "x": 60, "y": 20, "left": 60, "top": 20, "priority": 100, "words": ["terms"] },
                { "x": 100, "y": 20, "left": 100, "top": 20, "priority": 100, "words": ["testing"] },
                { "x": 140, "y": 20, "left": 140, "top": 20, "priority": 100, "words": ["tools"] },
                { "x": 180, "y": 20, "left": 180, "top": 20, "priority": 100, "words": ["top"] },
                { "x": 220, "y": 20, "left": 220, "top": 20, "priority": 100, "words": ["tracking"] }
            ],
            "scrollX": 0,
            "scrollY": 0
        })
        .to_string();
        let (cands, sx, sy) = parse_jump_candidates_json(&raw);
        assert_eq!(cands.len(), 6);

        // Query "t": successors are {'e', 'o', 'r'} -> 23 available >= 6 -> shows hints without e/o/r.
        match compute_jump_hints(&cands, "t", sx, sy, grid) {
            JumpMatchResult::Hints(sess) => {
                assert_eq!(sess.targets.len(), 6);
                for t in &sess.targets {
                    assert_eq!(t.label.len(), 1);
                    let ch = t.label.chars().next().unwrap();
                    assert!(
                        !matches!(ch, 'e' | 'o' | 'r'),
                        "label '{ch}' collided with successor"
                    );
                }
            }
            other => panic!("expected Hints, got {other:?}"),
        }

        // Query "te": 3 matches (team, terms, testing), successors {'a', 'r', 's'} excluded.
        match compute_jump_hints(&cands, "te", sx, sy, grid) {
            JumpMatchResult::Hints(sess) => {
                assert_eq!(sess.targets.len(), 3);
                // Pill sits right after "te": word.left (20) + 2 * char_w (8.0) = 36.
                assert_eq!(sess.targets[0].left, 36);
                for t in &sess.targets {
                    let ch = t.label.chars().next().unwrap();
                    assert!(
                        !matches!(ch, 'a' | 'r' | 's'),
                        "label '{ch}' collided with successor"
                    );
                }
            }
            other => panic!("expected Hints, got {other:?}"),
        }

        // Query "tea": 1 match -> Single("team").
        match compute_jump_hints(&cands, "tea", sx, sy, grid) {
            JumpMatchResult::Single(t) => assert_eq!(t.x, 20),
            other => panic!("expected Single, got {other:?}"),
        }

        // Query "tz": 0 matches -> NoMatches.
        assert!(matches!(
            compute_jump_hints(&cands, "tz", sx, sy, grid),
            JumpMatchResult::NoMatches
        ));

        // More matches than available keys -> TooMany.
        let many: Vec<JumpCandidate> = (0..28)
            .map(|i| JumpCandidate {
                target: mk_target("", i * 10, 20),
                words: vec![JumpWord {
                    text: "the".into(),
                    left: i * 10,
                    top: 20,
                    char_w: 8.0,
                }],
            })
            .collect();
        assert!(matches!(
            compute_jump_hints(&many, "t", 0, 0, grid),
            JumpMatchResult::TooMany
        ));
    }
}
