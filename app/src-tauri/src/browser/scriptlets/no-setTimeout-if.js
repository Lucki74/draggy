function draggyNoSetTimeoutIf(code = '', delay = '', ...unknown) {
  const { decode } = draggyScriptletTools();
  const [, not, wanted] = /^(!?)(.*)$/s.exec(decode(code));
  // `500`, `!500`, `100-500`, `100-` or `-500`.
  const range = /^(!?)(\d*)(-?)(\d*)$/.exec(decode(delay).trim());
  if (unknown.length || !range || range[0] === '-' || range[0] === '!') return;
  if (!wanted && !not && !range[0]) return;
  const from = Number(range[2]);
  const to = range[3] ? Number(range[4] || Infinity) : range[2] ? from : Infinity;
  const pattern = /^\/(.+)\/([a-z]*)$/s.exec(wanted);
  // Without `g` and `y`, which would make a test depend on the one before it.
  const expression = pattern && new RegExp(pattern[1], pattern[2].replace(/[gy]/g, ''));
  const isWanted = (text) => (expression ? expression.test(text) : text.includes(wanted)) !== (not === '!');
  const isInRange = (ms) => (ms >= from && ms <= to) !== (range[1] === '!');
  const stops = (callback, ms) => {
    try {
      const text = typeof callback === 'function' ? Function.prototype.toString.call(callback) : String(callback);
      return isWanted(text) && isInRange(Number(ms) || 0);
    } catch {
      return false;
    }
  };
  window.setTimeout = new Proxy(window.setTimeout, {
    apply(target, self, args) {
      // The page still gets a timer it can clear.
      if (stops(args[0], args[1])) args[0] = () => {};
      return Reflect.apply(target, self, args);
    },
  });
}
