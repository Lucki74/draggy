function draggyAbortOnPropertyRead(chain = '', ...unknown) {
  if (!chain || unknown.length) return;
  const { decode, follow } = draggyScriptletTools();
  const name = decode(chain);
  follow(window, name, (owner, key) => {
    Object.defineProperty(owner, key, { get() { throw new ReferenceError(name); }, set() {} });
  });
}
