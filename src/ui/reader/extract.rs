use super::{ExtractedArticle, ReaderScrollPos};
use crate::term::graphics::TermColors;

fn blend_rgb(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> (u8, u8, u8) {
    let mix = |x: u8, y: u8| {
        ((x as f32 * (1.0 - t) + y as f32 * t)
            .round()
            .clamp(0.0, 255.0)) as u8
    };
    (mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2))
}

fn hex_rgb((r, g, b): (u8, u8, u8)) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

const JS_CAPTURE_POS_FN: &str = include_str!("../../js/reader_capture_pos.js");
const JS_SCROLL_TO_POS_FN: &str = include_str!("../../js/reader_scroll_to_pos.js");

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
      const href = (node.getAttribute('href') || '').trim();
      if (!txt) return '';
      if (href) {{
        let resolved = href;
        try {{ resolved = new URL(href, location.href).href; }} catch (_) {{}}
        if (/^https?:\/\//i.test(resolved)) return `[${{txt}}](${{resolved}})`;
      }}
      return txt;
    }}
    if (tag === 'IMG') {{
      const alt = (node.getAttribute('alt') || '').trim();
      return alt ? `[Image: ${{alt}}]` : '';
    }}
    return Array.from(node.childNodes).map(inlineText).join('');
  }};

  const preBlockTags = new Set(['DIV', 'P', 'LI', 'TR', 'H1', 'H2', 'H3', 'H4', 'H5', 'H6']);
  const isPreBlock = (el) =>
    preBlockTags.has(el.tagName.toUpperCase()) ||
    (el.classList && (
      el.classList.contains('line') ||
      el.classList.contains('ec-line') ||
      el.classList.contains('cm-line') ||
      el.classList.contains('view-line')
    ));
  const preText = (node) => {{
    if (node.nodeType === 3) return node.nodeValue || '';
    if (node.nodeType !== 1) return '';
    if (node.tagName.toUpperCase() === 'BR') return '\n';
    let out = '';
    for (const child of node.childNodes) {{
      if (child.nodeType === 1 && isPreBlock(child)) {{
        const inner = preText(child);
        if (out.length > 0 && !out.endsWith('\n')) out += '\n';
        out += inner;
        if (!inner.endsWith('\n')) out += '\n';
      }} else {{
        out += preText(child);
      }}
    }}
    return out;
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
      const code = preText(node).replace(/\r\n/g, '\n').trimEnd();
      if (code) {{
        const fence = code.includes('```') ? '~~~~' : '```';
        md.push(fence);
        md.push(code);
        md.push(fence);
        md.push('');
      }}
      return;
    }}
    if (tag === 'BLOCKQUOTE') {{
      const t = inlineText(node).replace(/\s+/g, ' ').trim();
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
          const marker = tag === 'OL' ? `${{n}}. ` : '- ';
          if (li.querySelector && li.querySelector('pre, p, h1, h2, h3, h4, h5, h6, blockquote, ul, ol')) {{
            let emitted = false;
            for (const child of li.children) {{
              const ctag = child.tagName ? child.tagName.toUpperCase() : '';
              if (!emitted && (ctag === 'P' || ctag === 'H1' || ctag === 'H2' || ctag === 'H3' || ctag === 'H4' || ctag === 'H5' || ctag === 'H6')) {{
                const t = inlineText(child).replace(/\s+/g, ' ').trim();
                if (t) {{
                  md.push(marker + t);
                  md.push('');
                  emitted = true;
                  continue;
                }}
              }}
              walk(child);
            }}
            if (!emitted) {{
              const t = inlineText(li).replace(/\s+/g, ' ').trim();
              if (t) md.push(marker + t);
            }}
          }} else {{
            const t = inlineText(li).replace(/\s+/g, ' ').trim();
            if (t) md.push(marker + t);
          }}
          n++;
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

pub fn reader_overlay_mount_js(
    art: &ExtractedArticle,
    pos: Option<&ReaderScrollPos>,
    colors: &TermColors,
    max_width_ch: u16,
    font_size_px: u16,
) -> String {
    let bg = colors.bg.unwrap_or((22, 24, 29));
    let fg = colors.fg.unwrap_or((226, 229, 236));
    let is_light = (0.299 * bg.0 as f32 + 0.587 * bg.1 as f32 + 0.114 * bg.2 as f32) > 128.0;
    let link = colors.blue.unwrap_or(if is_light {
        (9, 105, 218)
    } else {
        (124, 196, 250)
    });
    let subheading = colors.cyan.unwrap_or(if is_light {
        (5, 80, 174)
    } else {
        (156, 220, 254)
    });
    let code_bg = hex_rgb(blend_rgb(bg, fg, 0.08));
    let border = hex_rgb(blend_rgb(bg, fg, 0.18));
    let muted = hex_rgb(blend_rgb(fg, bg, 0.35));
    let bg_hex = hex_rgb(bg);
    let fg_hex = hex_rgb(fg);
    let link_hex = hex_rgb(link);
    let subheading_hex = hex_rgb(subheading);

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
  root.style.cssText = 'position:fixed;inset:0;z-index:2147483647;background:{bg_hex};color:{fg_hex};overflow-y:auto;padding:40px 24px 96px;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif;font-size:{font_size_px}px;line-height:1.7;box-sizing:border-box;';
  const style = document.createElement('style');
  style.textContent = `
    #__chrominal_reader {{
      --cr-bg: {bg_hex};
      --cr-fg: {fg_hex};
      --cr-link: {link_hex};
      --cr-subheading: {subheading_hex};
      --cr-code-bg: {code_bg};
      --cr-border: {border};
      --cr-muted: {muted};
      background: var(--cr-bg) !important;
      color: var(--cr-fg) !important;
    }}
    #__chrominal_reader * {{ color: var(--cr-fg) !important; background-color: transparent !important; border-color: var(--cr-border) !important; }}
    #__chrominal_reader .cr-inner {{ max-width: {max_width_ch}ch; margin: 0 auto; }}
    #__chrominal_reader h1 {{ font-size: 1.9em; line-height: 1.25; margin: 0 0 12px; color: var(--cr-fg) !important; }}
    #__chrominal_reader h2, #__chrominal_reader h3, #__chrominal_reader h4 {{ color: var(--cr-subheading) !important; margin-top: 1.6em; line-height: 1.3; }}
    #__chrominal_reader a, #__chrominal_reader a * {{ color: var(--cr-link) !important; text-decoration: underline !important; }}
    #__chrominal_reader pre {{ background: var(--cr-code-bg) !important; padding: 14px 16px; border-radius: 6px; overflow-x: auto; font-size: 0.88em; line-height: 1.5; }}
    #__chrominal_reader code {{ background: var(--cr-code-bg) !important; padding: 2px 5px; border-radius: 4px; font-size: 0.9em; }}
    #__chrominal_reader pre code {{ background: transparent !important; padding: 0; }}
    #__chrominal_reader blockquote, #__chrominal_reader blockquote * {{ color: var(--cr-muted) !important; }}
    #__chrominal_reader blockquote {{ border-left: 3px solid var(--cr-subheading) !important; margin: 1em 0; padding: 4px 16px; }}
    #__chrominal_reader img {{ max-width: 100%; height: auto; border-radius: 4px; }}
    #__chrominal_reader .cr-meta {{ font-size: 0.82em; color: var(--cr-muted) !important; margin-bottom: 24px; padding-bottom: 12px; border-bottom: 1px solid var(--cr-border) !important; }}
    #__chrominal_reader ::selection {{ background: #f5cd41 !important; color: #141418 !important; }}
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
  for (const el of body.querySelectorAll('*')) {{
    el.removeAttribute('style');
    el.removeAttribute('class');
    el.removeAttribute('color');
    el.removeAttribute('bgcolor');
  }}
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
