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
