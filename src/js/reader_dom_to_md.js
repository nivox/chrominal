  const domToMarkdown = (root, title, byline, url, fallbackText) => {
    const md = [];
    md.push('# ' + title);
    md.push('');
    md.push('> Source: ' + url);
    if (byline) md.push('> Author: ' + byline);
    md.push('');

    const inlineText = (node) => {
      if (node.nodeType === 3) return (node.nodeValue || '').replace(/\s+/g, ' ');
      if (node.nodeType !== 1) return '';
      const tag = node.tagName.toUpperCase();
      if (tag === 'BR') return '\n';
      if (tag === 'CODE') return '`' + (node.textContent || '').trim() + '`';
      if (tag === 'A') {
        const txt = Array.from(node.childNodes).map(inlineText).join('').trim();
        const href = (node.getAttribute('href') || '').trim();
        if (!txt) return '';
        if (href) {
          let resolved = href;
          try { resolved = new URL(href, url).href; } catch (_) {}
          if (/^https?:\/\//i.test(resolved)) return `[${txt}](${resolved})`;
        }
        return txt;
      }
      if (tag === 'IMG') {
        const alt = (node.getAttribute('alt') || '').trim();
        return alt ? `[Image: ${alt}]` : '';
      }
      return Array.from(node.childNodes).map(inlineText).join('');
    };

    const preBlockTags = new Set(['DIV', 'P', 'LI', 'TR', 'H1', 'H2', 'H3', 'H4', 'H5', 'H6']);
    const isPreBlock = (el) =>
      preBlockTags.has(el.tagName.toUpperCase()) ||
      (el.classList && (
        el.classList.contains('line') ||
        el.classList.contains('ec-line') ||
        el.classList.contains('cm-line') ||
        el.classList.contains('view-line')
      ));
    const preText = (node) => {
      if (node.nodeType === 3) return node.nodeValue || '';
      if (node.nodeType !== 1) return '';
      if (node.tagName.toUpperCase() === 'BR') return '\n';
      let out = '';
      for (const child of node.childNodes) {
        if (child.nodeType === 1 && isPreBlock(child)) {
          const inner = preText(child);
          if (out.length > 0 && !out.endsWith('\n')) out += '\n';
          out += inner;
          if (!inner.endsWith('\n')) out += '\n';
        } else {
          out += preText(child);
        }
      }
      return out;
    };

    const blockTags = new Set([
      'DIV', 'SECTION', 'ARTICLE', 'TABLE', 'TR', 'P', 'UL', 'OL',
      'H1', 'H2', 'H3', 'H4', 'H5', 'H6', 'PRE', 'BLOCKQUOTE',
      'FIGCAPTION', 'DT', 'DD', 'SUMMARY', 'TD', 'TH'
    ]);
    const blockDescSel = 'table,p,ul,ol,h1,h2,h3,h4,h5,h6,pre,blockquote';
    const leafContainerTags = new Set(['DIV', 'SECTION', 'ARTICLE', 'FIGCAPTION', 'DT', 'DD', 'SUMMARY', 'TD', 'TH']);
    const containerBlockSel = 'div,section,article,table,tr,p,ul,ol,h1,h2,h3,h4,h5,h6,pre,blockquote,figcaption,dt,dd,summary';

    const flushInlineRun = (buf) => {
      if (!buf.length) return;
      const t = buf.join('').replace(/\s+/g, ' ').trim();
      buf.length = 0;
      if (t) {
        md.push(t);
        md.push('');
      }
    };

    const walk = (node) => {
      if (!node || node.nodeType !== 1) return;
      const tag = node.tagName.toUpperCase();
      if (tag === 'H1' || tag === 'H2' || tag === 'H3' || tag === 'H4' || tag === 'H5' || tag === 'H6') {
        const lvl = Math.min(4, Math.max(2, parseInt(tag[1], 10)));
        const t = (node.textContent || '').replace(/\s+/g, ' ').trim();
        if (t && t !== title) {
          md.push('#'.repeat(lvl) + ' ' + t);
          md.push('');
        }
        return;
      }
      if (tag === 'PRE') {
        const code = preText(node).replace(/\r\n/g, '\n').trimEnd();
        if (code) {
          const fence = code.includes('```') ? '~~~~' : '```';
          md.push(fence);
          md.push(code);
          md.push(fence);
          md.push('');
        }
        return;
      }
      if (tag === 'BLOCKQUOTE') {
        const t = inlineText(node).replace(/\s+/g, ' ').trim();
        if (t) {
          md.push('> ' + t);
          md.push('');
        }
        return;
      }
      if (tag === 'UL' || tag === 'OL') {
        let n = 1;
        for (const li of node.children) {
          if (li.tagName && li.tagName.toUpperCase() === 'LI') {
            const marker = tag === 'OL' ? `${n}. ` : '- ';
            if (li.querySelector && li.querySelector('pre, p, h1, h2, h3, h4, h5, h6, blockquote, ul, ol')) {
              let emitted = false;
              for (const child of li.children) {
                const ctag = child.tagName ? child.tagName.toUpperCase() : '';
                if (!emitted && (ctag === 'P' || ctag === 'H1' || ctag === 'H2' || ctag === 'H3' || ctag === 'H4' || ctag === 'H5' || ctag === 'H6')) {
                  const t = inlineText(child).replace(/\s+/g, ' ').trim();
                  if (t) {
                    md.push(marker + t);
                    md.push('');
                    emitted = true;
                    continue;
                  }
                }
                walk(child);
              }
              if (!emitted) {
                const t = inlineText(li).replace(/\s+/g, ' ').trim();
                if (t) md.push(marker + t);
              }
            } else {
              const t = inlineText(li).replace(/\s+/g, ' ').trim();
              if (t) md.push(marker + t);
            }
            n++;
          }
        }
        md.push('');
        return;
      }
      if (tag === 'TR') {
        if (node.querySelector && node.querySelector(blockDescSel)) {
          for (const child of node.children) walk(child);
          return;
        }
        const cells = [];
        for (const cell of node.children) {
          const ctag = cell.tagName ? cell.tagName.toUpperCase() : '';
          if (ctag === 'TD' || ctag === 'TH') {
            const t = inlineText(cell).replace(/\s+/g, ' ').trim();
            if (t) cells.push(t);
          }
        }
        if (cells.length > 0) {
          md.push(cells.join(cells.length >= 3 ? ' | ' : ' '));
        }
        return;
      }
      if (tag === 'TABLE') {
        const before = md.length;
        for (const child of node.children) walk(child);
        if (md.length > before) md.push('');
        return;
      }
      if (tag === 'P') {
        const t = inlineText(node).replace(/\s+/g, ' ').trim();
        if (t) {
          md.push(t);
          md.push('');
        }
        return;
      }
      if (leafContainerTags.has(tag)) {
        if (!(node.querySelector && node.querySelector(containerBlockSel))) {
          const t = inlineText(node).replace(/\s+/g, ' ').trim();
          if (t) {
            md.push(t);
            md.push('');
          }
          return;
        }
        const inlineBuf = [];
        for (const child of node.childNodes) {
          if (child.nodeType === 1 && blockTags.has(child.tagName.toUpperCase())) {
            flushInlineRun(inlineBuf);
            walk(child);
          } else {
            inlineBuf.push(inlineText(child));
          }
        }
        flushInlineRun(inlineBuf);
        return;
      }
      for (const child of node.children) walk(child);
    };

    walk(root);
    if (md.length <= 5) {
      const fallback = (fallbackText || '').trim();
      if (fallback) md.push(fallback);
    }

    return md.join('\n').replace(/\n{3,}/g, '\n\n').trim() + '\n';
  };
