pub const HINTS_QUERY_JS: &str = include_str!("../js/hints_query.js");
pub const INPUTS_QUERY_JS: &str = include_str!("../js/inputs_query.js");
pub const LINKS_QUERY_JS: &str = include_str!("../js/links_query.js");
pub const LINK_JUMP_CLEAR_HIGHLIGHT_JS: &str = include_str!("../js/link_jump_clear_highlight.js");
pub const TEXT_JUMP_CLEAR_HIGHLIGHT_JS: &str = include_str!("../js/text_jump_clear_highlight.js");
pub const OUTLINE_QUERY_JS: &str = include_str!("../js/outline_query.js");

const LINK_JUMP_SELECTOR: &str = r#"a[href],button,[role="button"],[role="link"],[role="tab"],[role="menuitem"],summary,input[type="submit"],input[type="button"],[onclick]"#;

/// Shared DOM word-measurement helper injected into both `text_jump_query_js`
/// and `link_jump_query_js` so links (`f`/`F`), caret (`c`), visual (`v`/`V`), and pointer (`m`)
/// jumps compute identical sub-pixel prefix right-edges (`rights`) and vertical
/// midpoints (`cy`).
const MEASURE_WORD_JS: &str = r#"
  const r10 = (v) => Math.round(v * 10) / 10;
  const measureWord = (node, pos, end, fallbackRect) => {
    const rawLen = (node.nodeValue || '').length;
    const wr = document.createRange();
    wr.setStart(node, pos);
    wr.setEnd(node, Math.min(end, rawLen));
    const wb = wr.getClientRects()[0] || fallbackRect;
    const wLen = Math.max(1, end - pos);
    const charW = wb.width > 0 ? wb.width / wLen : 8;
    const rights = [];
    const maxP = Math.min(wLen, 8);
    const pr = document.createRange();
    for (let k = 1; k <= maxP; k++) {
      pr.setStart(node, pos);
      pr.setEnd(node, Math.min(pos + k, rawLen));
      const pb = pr.getClientRects()[0];
      rights.push(pb && pb.width > 0 ? r10(pb.right) : r10(wb.left + k * charW));
    }
    return {
      wb,
      left: r10(wb.left),
      top: r10(wb.top),
      cy: r10(wb.top + wb.height / 2),
      charW,
      rights
    };
  };
"#;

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
  {MEASURE_WORD_JS}
  const items = [];
  const cached = [];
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
              const m = measureWord(node, pos, end, r);
              const inMain = !!(parent.closest && parent.closest('main,article,[role="main"]'));
              const priority = inMain ? 100 : 0;
              cached.push({{ node, pos, end, word }});
              items.push({{
                x: rx,
                y: ry,
                left: Math.round(m.wb.left),
                top: Math.round(m.wb.top),
                editable: false,
                href: '',
                priority,
                words: [{{ text: word, left: m.left, top: m.top, cy: m.cy, charW: m.charW, rights: m.rights }}]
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
  window.__chrominal_text_jump_matches = cached;
  return JSON.stringify({{ items, scrollX: Math.round(window.scrollX), scrollY: Math.round(window.scrollY) }});
}})()
"#
    )
}

pub fn text_jump_highlight_js(filter: &str) -> String {
    let escaped = serde_json::to_string(&filter.to_lowercase()).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"
(() => {{
  if (typeof CSS === 'undefined' || !CSS.highlights || typeof Highlight === 'undefined') return;
  const q = {escaped};
  if (!q) {{
    CSS.highlights.delete('chrominal-jump-prefix');
    CSS.highlights.delete('chrominal-jump-word');
    return;
  }}
  let st = document.getElementById('__chrominal_text_hl_style');
  if (!st) {{
    st = document.createElement('style');
    st.id = '__chrominal_text_hl_style';
    st.textContent = '::highlight(chrominal-jump-prefix) {{ background-color: rgba(245, 205, 65, 0.85); color: #141418; }} ::highlight(chrominal-jump-word) {{ background-color: rgba(245, 205, 65, 0.28); }}';
    (document.head || document.documentElement).appendChild(st);
  }}
  const matches = window.__chrominal_text_jump_matches || [];
  const prefixRanges = [];
  const wordRanges = [];
  for (const m of matches) {{
    if (!m || !m.word || !m.word.startsWith(q)) continue;
    if (!m.node || !m.node.isConnected) continue;
    const rawLen = (m.node.nodeValue || '').length;
    const pEnd = Math.min(m.pos + q.length, rawLen);
    const wEnd = Math.min(m.end, rawLen);
    if (m.pos >= pEnd) continue;
    try {{
      const pr = document.createRange();
      pr.setStart(m.node, m.pos);
      pr.setEnd(m.node, pEnd);
      prefixRanges.push(pr);
      if (wEnd > pEnd) {{
        const wr = document.createRange();
        wr.setStart(m.node, pEnd);
        wr.setEnd(m.node, wEnd);
        wordRanges.push(wr);
      }}
    }} catch (_) {{}}
  }}
  if (prefixRanges.length > 0) {{
    CSS.highlights.set('chrominal-jump-prefix', new Highlight(...prefixRanges));
  }} else {{
    CSS.highlights.delete('chrominal-jump-prefix');
  }}
  if (wordRanges.length > 0) {{
    CSS.highlights.set('chrominal-jump-word', new Highlight(...wordRanges));
  }} else {{
    CSS.highlights.delete('chrominal-jump-word');
  }}
}})()
"#
    )
}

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
    st.textContent = '[data-chrominal-link-hl="1"], #__chrominal_reader [data-chrominal-link-hl="1"] {{ outline: 2px solid #f5cd41 !important; outline-offset: 1px !important; background-color: rgba(245, 205, 65, 0.22) !important; border-radius: 3px !important; }}';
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
  {MEASURE_WORD_JS}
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
            words.push({{ text: w, left: r10(r.left + pos * charW), top: r10(r.top), cy: r10(r.top + r.height / 2), charW }});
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
              const m = measureWord(tn, pos, end, el.getClientRects()[0] || r);
              seen.add(w);
              words.push({{
                text: w,
                left: m.left,
                top: m.top,
                cx: Math.round(Math.max(0, Math.min(vw - 1, m.wb.left + m.wb.width / 2))),
                cy: m.cy,
                charW: m.charW,
                rights: m.rights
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
      ? Math.round(Math.max(0, Math.min(vh - 1, words[0].cy)))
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
