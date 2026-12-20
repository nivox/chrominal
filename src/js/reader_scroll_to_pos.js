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
