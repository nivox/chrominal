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
