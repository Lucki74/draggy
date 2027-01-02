// The origin is part of the answer, so a yes given on one site is not used on the next.
// With a point it describes what a click there would press, else what has the focus.
((point) => ({ origin: location.origin, ...(() => {
  let at = point;
  const inside = (root) => (at ? root.elementFromPoint(at.x, at.y) : root.activeElement);
  let el = inside(document);
  let clickable = false;
  let sealed = false;
  const roles = ['button', 'link', 'menuitem', 'checkbox', 'switch', 'tab', 'option'].map((role) => `[role~="${role}"]`);
  const pressed = ['button', 'a[href]', 'input', 'select', 'textarea', 'summary', 'label', ...roles].join();
  for (;;) {
    let inner = null;
    if (el && el.shadowRoot) inner = inside(el.shadowRoot);
    else if (el && ['IFRAME', 'FRAME', 'OBJECT', 'EMBED'].includes(el.tagName)) {
      const box = el.getBoundingClientRect();
      if (at) at = { x: at.x - box.left - el.clientLeft, y: at.y - box.top - el.clientTop };
      let page = null;
      try { page = el.contentDocument; } catch { page = null; }
      // Another site's frame cannot be read, so nothing says what a click in it presses.
      if (point && !page) return { kind: 'frame' };
      inner = page && inside(page);
      if (!inner) return { kind: 'unknown' };
    }
    if (!inner || inner === el) break;
    el = inner;
  }
  // A click lands on the innermost part, such as an icon, and the button or label around it takes it.
  if (point && el) {
    const around = (part) => part.assignedSlot || part.parentElement || part.getRootNode().host || null;
    let part = el;
    while (part && !part.matches(pressed)) part = around(part);
    if (part) el = (part.tagName === 'LABEL' && part.control) || part;
    // A component that keeps its inside to itself says nothing of what a click in it presses.
    else if (el.tagName.includes('-') && !el.shadowRoot && customElements.get(el.localName)) clickable = sealed = true;
    else {
      // A page can make anything a button; the hand pointer or a click handler is what tells.
      const looksClickable = (part) => getComputedStyle(part).cursor === 'pointer' || Boolean(part.onclick);
      const inPage = (part) => part && part.tagName !== 'BODY' && part.tagName !== 'HTML';
      let next = el;
      while (inPage(next) && !looksClickable(next)) next = around(next);
      for (; inPage(next) && looksClickable(next); next = around(next)) {
        el = next;
        clickable = true;
      }
    }
  }
  if (!el || el.tagName === 'BODY' || el.tagName === 'HTML') return { kind: 'page' };
  if (point && el.matches(':disabled')) return { kind: 'unknown' };
  const nameOf = (el) => {
    const labelled = (el.getAttribute('aria-labelledby') || '').split(/\s+/).filter(Boolean).map((id) => {
      const label = el.getRootNode().getElementById(id);
      return label ? label.textContent : '';
    });
    const images = Array.from(el.querySelectorAll('img[alt], [aria-label], svg title')).slice(0, 5).map((part) =>
      part.getAttribute('alt') || part.getAttribute('aria-label') || part.textContent);
    const labels = Array.from(el.labels || []).map((label) => label.textContent);
    // What the buttons inside a larger area say is about them, not about the area.
    const inner = clickable ? Array.from(el.querySelectorAll(pressed)).map((part) => part.innerText).filter(Boolean) : [];
    const own = inner.reduce((text, part) => text.replace(part, ' '), String(el.innerText || ''));
    const texts = [el.getAttribute('aria-label'), ...labelled, own, ...labels, ['submit', 'button', 'reset'].includes(el.type) ? el.value : '', el.title, el.alt, ...images]
      .map((text) => String(text || '').replace(/\s+/g, ' ').trim().slice(0, 200));
    const all = Array.from(new Set(texts.filter(Boolean)));
    // Beside a longer text the short one, such as "Delete", is what the press does.
    const words = (text) => text.split(' ').length;
    const short = all.filter((text) => words(text) <= 5);
    return (words(all.join(' ')) > 5 && short.length ? short : all).join(' ');
  };
  // An icon has no text a person could read, so what the page calls it has to do.
  const named = (el) => {
    const name = nameOf(el);
    if (name.replace(/[\s\uE000-\uF8FF]/g, '')) return { name };
    if (sealed) return { name: '', hint: '' };
    const parts = [el, ...el.querySelectorAll('*')].slice(0, 8).flatMap((part) => [
      part.localName.includes('-') ? part.localName : '',
      ...['id', 'class', 'name', 'data-testid', 'data-action', 'data-icon', 'src', 'href', 'xlink:href'].map((key) => part.getAttribute(key)),
    ]);
    return { name: '', hint: parts.filter(Boolean).join(' ').replace(/([a-z])([A-Z])/g, '$1 $2').replace(/[^\p{L}]+/gu, ' ').trim().slice(0, 300) };
  };
  // Enter in a form presses its first submit button, so the question is about that button.
  const form = el.form || el.closest('form');
  const button = form && Array.from(el.getRootNode().querySelectorAll('button, input')).find((other) =>
    other.form === form && ['submit', 'image'].includes(other.type));
  const submits = button ? { submits: nameOf(button) } : {};
  // Some searches say so only in the address they open. One that is just the page's own says nothing.
  const opensSearch = () => {
    const from = button && button.hasAttribute('formaction') ? button.getAttribute('formaction') : form.getAttribute('action');
    const action = (from || '').trim();
    if (!action || '?#'.includes(action[0])) return false;
    let opens = null;
    try { opens = new URL(action, el.baseURI); } catch { return false; }
    return ['http:', 'https:'].includes(opens.protocol) && /\/search\/?$/.test(opens.pathname);
  };
  // A field without a name is never sent, and nobody types in one that is not drawn. Bing's form holds two such fields.
  const isLeftOut = (part) => {
    if (part.getAttribute('name')) return false;
    for (let at = part; at; at = at.parentElement) if (getComputedStyle(at).display === 'none') return true;
    return false;
  };
  // The one field of a form that says it is a search and posts nothing. A second field could carry a message.
  const searchBox = () => {
    const says = 'search, [role~="search"]';
    const notTyped = ['hidden', 'checkbox', 'radio', 'submit', 'image', 'button', 'reset'];
    const typed = Array.from(form.elements).filter((part) => part.tagName === 'TEXTAREA' || (part.tagName === 'INPUT' && !notTyped.includes(part.type))).filter((part) => !isLeftOut(part));
    const methods = [form.getAttribute('method'), button && button.getAttribute('formmethod')].filter(Boolean);
    if (typed.length !== 1 || methods.some((method) => method.toLowerCase() !== 'get')) return null;
    return typed[0].type === 'search' || typed[0].matches('[role~="searchbox"]') || form.closest(says) || opensSearch() ? typed[0] : null;
  };
  const box = form && searchBox();
  const search = box && (el === box || el === button) ? { search: true } : {};
  const tag = el.tagName;
  const type = String(el.type || '').toLowerCase();
  if (tag === 'TEXTAREA' || tag === 'SELECT') return { kind: 'field', ...submits, ...search };
  const name = named(el);
  if (tag === 'INPUT') {
    if (type === 'checkbox' || type === 'radio') return { kind: 'toggle', role: 'checkbox', ...name, ...submits };
    if (type === 'submit' || type === 'image') return { kind: 'control', role: 'button', ...name, inputType: 'submit', ...search };
    if (type === 'button' || type === 'reset') return { kind: 'control', role: 'button', ...name };
    return { kind: 'field', ...submits, ...search };
  }
  if (tag === 'BUTTON') return { kind: 'control', role: 'button', ...name, inputType: type === 'submit' && el.form ? 'submit' : '', ...search };
  if (tag === 'SUMMARY') return { kind: 'control', role: 'button', ...name };
  const role = (el.getAttribute('role') || '').trim().split(/\s+/)[0].toLowerCase();
  if (['button', 'link', 'menuitem', 'checkbox', 'switch', 'tab', 'option'].includes(role)) return { kind: 'control', role, ...name };
  if (tag === 'A' && el.href) return { kind: 'control', role: 'link', ...name };
  if (el.isContentEditable) return { kind: 'field', ...submits };
  // A long text is what the area holds, not what a click on it does.
  if (clickable && (name.name || '').length <= 80) return { kind: 'control', role: 'area', ...name };
  return { kind: 'unknown' };
})() }))
