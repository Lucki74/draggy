// Runs at the start of every document in the pane, in a script world the page cannot see: asks the app what to hide on
// this document's own host, and hides it.
(() => {
  // A frame without an address of its own belongs to the page that made it.
  const host = location.hostname || (self.origin.includes('://') ? new URL(self.origin).hostname : '');
  // Once per document. A new one may get the window of the empty one before it.
  if (!host || self.draggyHidesIn === document) return;
  self.draggyHidesIn = document;
  // A page's security policy may forbid style elements, and has no say over this kind of sheet.
  const sheet = new CSSStyleSheet();
  let hiding = false;
  const keep = () => {
    if (!document.adoptedStyleSheets.includes(sheet)) document.adoptedStyleSheets.push(sheet);
  };
  // A page can replace the sheets of its document, and this one with them.
  const watcher = new MutationObserver(keep);
  const hide = (selectors) => {
    // Important rules in a layer win over the page's own, as the rules in WebKit's lists do.
    sheet.replaceSync('@layer{}');
    const [layer] = sheet.cssRules;
    for (const selector of selectors) {
      // One by one, so that a selector WebKit cannot read takes no other with it.
      try {
        layer.insertRule(`${selector}{display:none!important}`);
      } catch {}
    }
    if (hiding === layer.cssRules.length > 0) return;
    hiding = !hiding;
    if (!hiding) return watcher.disconnect();
    keep();
    watcher.observe(document, { childList: true, subtree: true });
  };
  // The app calls this when the blocker is switched or has newer lists.
  self.draggyAskHides = () =>
    webkit.messageHandlers.draggyHides.postMessage(host).then(
      (answer) => hide(JSON.parse(answer)),
      () => {},
    );
  // A page that comes back as it was left may have missed that.
  addEventListener('pageshow', (event) => {
    if (event.persisted) self.draggyAskHides();
  });
  self.draggyAskHides();
})();
