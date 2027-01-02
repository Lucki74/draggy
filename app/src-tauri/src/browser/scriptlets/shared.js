function draggyScriptletTools() {
  // The app's copy of the lists has every argument percent-encoded.
  const decode = (text) => {
    try { return decodeURIComponent(text); } catch { return text; }
  };
  const holds = (value) => value !== null && (typeof value === 'object' || typeof value === 'function');
  // Calls `reached(owner, key)` for the last name of a chain such as `player.ads.show`, and waits for the names before
  // it that the page has not set yet.
  const follow = (owner, chain, reached) => {
    const dot = chain.indexOf('.');
    if (dot === -1) return reached(owner, chain);
    const key = chain.slice(0, dot);
    const rest = chain.slice(dot + 1);
    let value = owner[key];
    if (holds(value)) return follow(value, rest, reached);
    const known = Object.getOwnPropertyDescriptor(owner, key);
    // A value of the browser itself, such as `document.body` before there is one, must keep coming from the browser.
    if (known ? !known.configurable : key in owner) return;
    // Not enumerable: some rules put it on `Object.prototype`, where every loop of the page would meet it.
    Object.defineProperty(owner, key, {
      configurable: true,
      get() { return known?.get ? known.get.call(this) : value; },
      set(next) {
        value = next;
        known?.set?.call(this, next);
        if (!holds(next)) return;
        try { follow(next, rest, reached); } catch { /* the page's own assignment must go through */ }
      },
    });
  };
  return { decode, holds, follow };
}
