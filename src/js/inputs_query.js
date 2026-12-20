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
