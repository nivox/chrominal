(() => {
  const st = document.getElementById('__chrominal_link_hl_style');
  if (st) st.remove();
  for (const el of document.querySelectorAll('[data-chrominal-link-hl]')) {
    el.removeAttribute('data-chrominal-link-hl');
  }
})()
