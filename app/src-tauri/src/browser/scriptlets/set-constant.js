function draggySetConstant(chain = '', text = '', when = '1', ...unknown) {
  const { decode, follow } = draggyScriptletTools();
  const constants = {
    undefined: undefined, null: null, true: true, false: false,
    // The lists write an empty text as '' and the app's copy of them as nothing.
    '': '', "''": '', '""': '', emptyStr: '',
    '[]': [], emptyArr: [], '{}': {}, emptyObj: {},
    noopFunc() {}, trueFunc: () => true, falseFunc: () => false, throwFunc() { throw new Error(); },
  };
  const name = decode(text);
  const isNumber = /^-?\d+$/.test(name) && Math.abs(Number(name)) <= 0x7fff;
  if (!chain || unknown.length || !(isNumber || Object.hasOwn(constants, name))) return;
  const constant = isNumber ? Number(name) : constants[name];
  // The page keeps a value of another kind: the rule was made for an older version of it.
  const differs = (value) => value != null && constant != null && typeof value !== typeof constant;
  const put = () => follow(window, decode(chain), (owner, key) => {
    let before;
    // A getter of the browser refuses to run on a prototype, such as `Navigator.prototype`.
    try { before = owner[key]; } catch { /* nothing to compare with */ }
    if (differs(before)) return;
    let value = constant;
    let ours = true;
    try {
      Object.defineProperty(owner, key, {
        get: () => value,
        set(next) {
          if (ours && !differs(next)) return;
          ours = false;
          value = next;
        },
      });
    } catch {
      owner[key] = constant;
    }
  });
  const waits = { 1: 0, 2: 1, interactive: 1, end: 1, 3: 2, complete: 2, idle: 2 };
  if (!Object.hasOwn(waits, when)) return;
  const reached = ['loading', 'interactive', 'complete'].indexOf(document.readyState);
  if (waits[when] <= reached) return put();
  const event = waits[when] === 1 ? 'DOMContentLoaded' : 'load';
  window.addEventListener(event, () => { try { put(); } catch { /* nothing to set */ } }, { once: true });
}
