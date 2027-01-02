function draggyJsonPrune(remove = '', required = '', ...unknown) {
  const { decode, holds } = draggyScriptletTools();
  const paths = (text) => decode(text).split(/\s+/).filter(Boolean).map((path) => path.split('.'));
  const removed = paths(remove);
  const needed = paths(required);
  if (!removed.length || unknown.length) return;
  // Whether the path is there. With `drop` the value at its end is deleted, or the entry a `[-]` or `{-}` stands for.
  const find = (node, [key, ...rest], drop) => {
    if (!holds(node)) return false;
    if (!rest.length) {
      const keys = drop && key === '*' ? Object.keys(node) : Object.hasOwn(node, key) ? [key] : [];
      if (drop) keys.forEach((name) => delete node[name]);
      return keys.length > 0;
    }
    if (drop && key === '[-]' && Array.isArray(node)) {
      let found = false;
      for (let at = node.length - 1; at >= 0; at -= 1) {
        if (!find(node[at], rest, false)) continue;
        node.splice(at, 1);
        found = true;
      }
      return found;
    }
    if (drop && key === '{-}') {
      const matches = Object.keys(node).filter((name) => find(node[name], rest, false));
      matches.forEach((name) => delete node[name]);
      return matches.length > 0;
    }
    if (key === '*' || key === '{}' || (key === '[]' && Array.isArray(node))) {
      return Object.keys(node).map((name) => find(node[name], rest, drop)).includes(true);
    }
    return Object.hasOwn(node, key) && find(node[key], rest, drop);
  };
  const prune = (value) => {
    try {
      if (needed.every((path) => find(value, path, false))) removed.forEach((path) => find(value, path, true));
    } catch { /* the page gets what it asked for */ }
    return value;
  };
  JSON.parse = new Proxy(JSON.parse, {
    apply: (target, self, args) => prune(Reflect.apply(target, self, args)),
  });
  Response.prototype.json = new Proxy(Response.prototype.json, {
    apply: (target, self, args) => Reflect.apply(target, self, args).then(prune),
  });
}
