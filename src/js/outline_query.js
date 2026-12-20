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
