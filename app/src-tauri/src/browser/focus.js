(() => {
  let el = document.activeElement;
  for (;;) {
    let inner = null;
    if (el && el.shadowRoot) inner = el.shadowRoot.activeElement;
    else if (el && (el.tagName === 'IFRAME' || el.tagName === 'FRAME')) {
      try { inner = el.contentDocument && el.contentDocument.activeElement; } catch { inner = null; }
      if (!inner) return { kind: 'unknown' };
    }
    if (!inner) break;
    el = inner;
  }
  if (!el || el.tagName === 'BODY' || el.tagName === 'HTML') return { kind: 'page' };
  const tag = el.tagName;
  const type = String(el.type || '').toLowerCase();
  if (tag === 'TEXTAREA' || tag === 'SELECT') return { kind: 'field' };
  const labelled = (el.getAttribute('aria-labelledby') || '').split(/\s+/).filter(Boolean).map((id) => {
    const label = el.getRootNode().getElementById(id);
    return label ? label.textContent : '';
  });
  const images = Array.from(el.querySelectorAll('img[alt], [aria-label], svg title')).slice(0, 5).map((part) =>
    part.getAttribute('alt') || part.getAttribute('aria-label') || part.textContent);
  const labels = Array.from(el.labels || []).map((label) => label.textContent);
  const texts = [el.getAttribute('aria-label'), ...labelled, el.innerText, ...labels, ['submit', 'button', 'reset'].includes(type) ? el.value : '', el.title, ...images]
    .map((text) => String(text || '').replace(/\s+/g, ' ').trim().slice(0, 200));
  const name = Array.from(new Set(texts.filter(Boolean))).join(' ');
  if (tag === 'INPUT') {
    if (type === 'checkbox' || type === 'radio') return { kind: 'toggle', role: 'checkbox', name };
    if (type === 'submit' || type === 'image') return { kind: 'control', role: 'button', name, inputType: 'submit' };
    if (type === 'button' || type === 'reset') return { kind: 'control', role: 'button', name };
    return { kind: 'field' };
  }
  if (tag === 'BUTTON') return { kind: 'control', role: 'button', name, inputType: type === 'submit' && el.form ? 'submit' : '' };
  if (tag === 'SUMMARY') return { kind: 'control', role: 'button', name };
  const role = (el.getAttribute('role') || '').trim().split(/\s+/)[0].toLowerCase();
  if (['button', 'link', 'menuitem', 'checkbox', 'switch', 'tab', 'option'].includes(role)) return { kind: 'control', role, name };
  if (tag === 'A' && el.href) return { kind: 'control', role: 'link', name };
  if (el.isContentEditable) return { kind: 'field' };
  return { kind: 'unknown' };
})()
