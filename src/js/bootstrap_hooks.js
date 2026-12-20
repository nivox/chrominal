(() => {
  if (window.__chrominalHooksInstalled) return;
  window.__chrominalHooksInstalled = true;
  const isEditable = (el) => {
    if (!el) return false;
    const tag = (el.tagName || '').toUpperCase();
    if (tag === 'TEXTAREA') return !el.readOnly && !el.disabled;
    if (tag === 'INPUT') {
      const t = (el.type || 'text').toLowerCase();
      return !['button','submit','reset','checkbox','radio','file','image','range','color'].includes(t) && !el.readOnly && !el.disabled;
    }
    return !!el.isContentEditable;
  };
  document.addEventListener('focusin', (e) => {
    try { window.__chrominal_focus(isEditable(e.target) ? '1' : '0'); } catch (_) {}
  }, true);
  document.addEventListener('focusout', () => {
    setTimeout(() => {
      try { window.__chrominal_focus(isEditable(document.activeElement) ? '1' : '0'); } catch (_) {}
    }, 0);
  }, true);
  const sendCopy = (text) => {
    if (typeof text === 'string' && text.length > 0) {
      try { window.__chrominal_copy(text); } catch (_) {}
    }
  };
  document.addEventListener('copy', () => {
    try { sendCopy(String(window.getSelection() || '')); } catch (_) {}
  }, true);
  document.addEventListener('cut', () => {
    try { sendCopy(String(window.getSelection() || '')); } catch (_) {}
  }, true);
  let lastHasSel = false;
  document.addEventListener('selectionchange', () => {
    try {
      const hasSel = String(window.getSelection() || '').length > 0;
      if (hasSel !== lastHasSel) {
        lastHasSel = hasSel;
        window.__chrominal_selection(hasSel ? '1' : '0');
      }
    } catch (_) {}
  });
  let lastScrollPct = -1;
  let scrollTimer = null;
  const reportScroll = () => {
    scrollTimer = null;
    try {
      const reader = document.getElementById('__chrominal_reader');
      let pct = 0;
      if (reader) {
        const maxS = Math.max(0, reader.scrollHeight - reader.clientHeight);
        pct = maxS > 0
          ? Math.min(100, Math.max(0, Math.round((reader.scrollTop / maxS) * 100)))
          : 100;
      } else {
        const doc = document.documentElement;
        const body = document.body;
        const maxS = Math.max(
          0,
          Math.max(doc ? doc.scrollHeight : 0, body ? body.scrollHeight : 0) - window.innerHeight
        );
        pct = maxS > 0
          ? Math.min(100, Math.max(0, Math.round(((window.scrollY || 0) / maxS) * 100)))
          : 0;
      }
      if (pct !== lastScrollPct) {
        lastScrollPct = pct;
        window.__chrominal_scroll(String(pct));
      }
    } catch (_) {}
  };
  window.__chrominalReportScroll = () => {
    lastScrollPct = -1;
    reportScroll();
  };
  const scheduleScroll = () => {
    if (!scrollTimer) scrollTimer = setTimeout(reportScroll, 50);
  };
  document.addEventListener('scroll', scheduleScroll, true);
  window.addEventListener('resize', scheduleScroll, { passive: true });
  window.addEventListener('load', scheduleScroll, { passive: true });
  document.addEventListener('contextmenu', (e) => {
    if (e.defaultPrevented) return;
    setTimeout(() => {
      if (e.defaultPrevented) return;
      try {
        const el = e.target && e.target.nodeType === 1 ? e.target : null;
        const link = el && el.closest ? el.closest('a[href]') : null;
        const img = el && el.tagName === 'IMG' && el.src ? String(el.src) : '';
        const sel = String(window.getSelection() || '').trim();
        window.__chrominal_contextmenu(JSON.stringify({
          x: Math.round(e.clientX),
          y: Math.round(e.clientY),
          href: link ? String(link.href || '') : '',
          src: img,
          selection: sel,
          editable: isEditable(el),
        }));
      } catch (_) {}
    }, 0);
  }, false);
  if (navigator.clipboard && navigator.clipboard.writeText) {
    const orig = navigator.clipboard.writeText.bind(navigator.clipboard);
    navigator.clipboard.writeText = (text) => {
      sendCopy(String(text));
      return orig(text).catch(() => {});
    };
  }
  if (navigator.credentials) {
    const rejectPasskey = (orig) => function(opts) {
      if (opts && opts.publicKey && opts.mediation !== 'conditional') {
        try { window.__chrominal_notice('Passkey blocked'); } catch (_) {}
        return Promise.reject(new DOMException('Passkey unavailable in headless terminal', 'NotAllowedError'));
      }
      return orig.apply(this, arguments);
    };
    if (navigator.credentials.get) {
      navigator.credentials.get = rejectPasskey(navigator.credentials.get);
    }
    if (navigator.credentials.create) {
      navigator.credentials.create = rejectPasskey(navigator.credentials.create);
    }
  }
})();
