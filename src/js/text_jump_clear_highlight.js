(() => {
  window.__chrominal_text_jump_matches = null;
  if (typeof CSS !== 'undefined' && CSS.highlights) {
    CSS.highlights.delete('chrominal-jump-prefix');
    CSS.highlights.delete('chrominal-jump-word');
  }
  const st = document.getElementById('__chrominal_text_hl_style');
  if (st) st.remove();
})()
