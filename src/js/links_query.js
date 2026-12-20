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
