// The origin is part of the answer, so a yes given on one site is not used on the next.
(() => ({ origin: location.origin, ...(() => {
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
  const nameOf = (el) => {
    const labelled = (el.getAttribute('aria-labelledby') || '').split(/\s+/).filter(Boolean).map((id) => {
      const label = el.getRootNode().getElementById(id);
      return label ? label.textContent : '';
    });
    const images = Array.from(el.querySelectorAll('img[alt], [aria-label], svg title')).slice(0, 5).map((part) =>
      part.getAttribute('alt') || part.getAttribute('aria-label') || part.textContent);
    const labels = Array.from(el.labels || []).map((label) => label.textContent);
    const texts = [el.getAttribute('aria-label'), ...labelled, el.innerText, ...labels, ['submit', 'button', 'reset'].includes(el.type) ? el.value : '', el.title, el.alt, ...images]
      .map((text) => String(text || '').replace(/\s+/g, ' ').trim().slice(0, 200));
    return Array.from(new Set(texts.filter(Boolean))).join(' ');
  };
  // Enter in a form presses its first submit button, so the question is about that button.
  const form = el.form || el.closest('form');
  const button = form && Array.from(el.getRootNode().querySelectorAll('button, input')).find((other) =>
    other.form === form && ['submit', 'image'].includes(other.type));
  const submits = button ? { submits: nameOf(button) } : {};
  const tag = el.tagName;
  const type = String(el.type || '').toLowerCase();
  if (tag === 'TEXTAREA' || tag === 'SELECT') return { kind: 'field', ...submits };
  const name = nameOf(el);
  if (tag === 'INPUT') {
    if (type === 'checkbox' || type === 'radio') return { kind: 'toggle', role: 'checkbox', name, ...submits };
    if (type === 'submit' || type === 'image') return { kind: 'control', role: 'button', name, inputType: 'submit' };
    if (type === 'button' || type === 'reset') return { kind: 'control', role: 'button', name };
    return { kind: 'field', ...submits };
  }
  if (tag === 'BUTTON') return { kind: 'control', role: 'button', name, inputType: type === 'submit' && el.form ? 'submit' : '' };
  if (tag === 'SUMMARY') return { kind: 'control', role: 'button', name };
  const role = (el.getAttribute('role') || '').trim().split(/\s+/)[0].toLowerCase();
  if (['button', 'link', 'menuitem', 'checkbox', 'switch', 'tab', 'option'].includes(role)) return { kind: 'control', role, name };
  if (tag === 'A' && el.href) return { kind: 'control', role: 'link', name };
  if (el.isContentEditable) return { kind: 'field', ...submits };
  return { kind: 'unknown' };
})() }))()
