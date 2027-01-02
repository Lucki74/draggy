/** Runs first in every framed page, before anything a server or a model wrote. The policy the page is served under stops
 * what a policy can stop. This closes what no policy covers, so it keeps its own copies of what it calls: the page may
 * replace any of them later. Injected as text by framePage.ts, never imported. */
function startFramePage({ looks, armed, passwordNote, handler }) {
  const { apply } = Reflect;
  const { append, remove } = Element.prototype;
  const { defineProperty, getOwnPropertyDescriptor, getOwnPropertyNames, freeze } = Object;
  const app = window.parent;
  const { nonce } = document.currentScript;
  const fix = (owner, name, value) => defineProperty(owner, name, { value });
  /** For a name that a page may give to something of its own. */
  const offer = (name, value) => defineProperty(window, name, { value, writable: true, configurable: true });
  const XHTML = "http://www.w3.org/1999/xhtml";

  // What goes wrong is told once. The page keeps what it has drawn.
  let isTrying = false;
  let hasTold = false;
  // The last error on its way out, where the engine does not say what it was.
  let noted;
  const { setTimeout: later } = window;
  const forget = () => void (noted = undefined);
  // WebKit quotes the code in its errors, and the page's author never wrote what loopGuard.ts put in.
  const textOf = (error) =>
    `${error instanceof Error ? error.message : error}`
      .replace(/\{try\{draggyStep\(\);return (.*?)\}catch\(error\)\{throw draggyNote\(error\)\}\}/gs, "$1")
      .replace(/\(\(\)=>\{try\{return (.*?)\}catch\(error\)\{throw draggyNote\(error\)\}\}\)\(\)/gs, "$1")
      .replace(/(?:try\{)?draggyStep\(\)[;,]|\}catch\(error\)\{throw draggyNote\(error\)\}/g, "")
      .slice(0, 300);
  defineProperty(window, "draggyNote", {
    value: (error) => {
      if (!noted) later(forget);
      noted = { error };
      return error;
    },
  });
  const tell = (trouble) => {
    // That it was stopped matters more than an error before it.
    if (!hasTold || trouble.isSlow) app.postMessage({ type: "trouble", ...trouble }, "*");
    hasTold = true;
  };
  window.addEventListener(
    "error",
    (event) => {
      if (isTrying) {
        event.stopImmediatePropagation();
        event.preventDefault();
        return;
      }
      if (!(event instanceof ErrorEvent) || event.message.startsWith("ResizeObserver loop")) return;
      // Where the engine hides the text, only what the page wrote down is known to be an error of its own: the engine's
      // note about a ResizeObserver, which breaks nothing, looks the same.
      if (!event.error && !noted && event.message.startsWith("Script error")) return;
      tell({ text: textOf(event.error || !noted ? event.message : noted.error) });
    },
    true,
  );
  // A sound that may not play and a copy that may not happen leave the page as it was. An error leaves it half done.
  window.addEventListener("unhandledrejection", ({ reason }) => {
    if (reason instanceof Error && !(reason instanceof DOMException)) tell({ text: textOf(reason) });
  });

  // loopGuard.ts has every loop and function ask here. A message to itself arrives as soon as the script lets go, so a
  // game that runs for an hour is never stopped.
  const now = performance.now.bind(performance);
  const pause = new MessageChannel();
  const askForPause = pause.port2.postMessage.bind(pause.port2);
  const { min } = Math;
  // The first picture may take longer than the answer to a click.
  let longest = 3000;
  window.addEventListener("load", () => later(() => void (longest = 1000)));
  let calls = 0;
  let every = 1;
  let last = 0;
  let spent = 0;
  let isStopped = false;
  pause.port1.onmessage = () => {
    last = 0;
    every = 1;
  };
  fix(window, "draggyStep", () => {
    calls += 1;
    if (calls < every && !isStopped) return;
    calls = 0;
    const time = now();
    if (last === 0) {
      spent = 0;
      askForPause(0);
    } else {
      // One long wait is never enough: the computer may have slept.
      spent += min(time - last, 500);
      // Reading the clock costs more than most steps, so quick ones share one look at it.
      every = time - last < 1 ? min(every * 2, 64) : 1;
    }
    last = time;
    if (!isStopped && spent > longest) {
      isStopped = true;
      tell({ isSlow: true });
    }
    if (isStopped) throw new Error("Stopped: this page was busy for too long.");
  });

  // What the user does next gets a new chance. A page cannot make such an event itself.
  for (const kind of ["pointerdown", "keydown"]) {
    window.addEventListener(
      kind,
      ({ isTrusted }) => {
        if (!isTrusted || !isStopped) return;
        isStopped = false;
        last = 0;
      },
      true,
    );
  }

  // Peer connections go past the policy, whatever it says.
  for (const name of getOwnPropertyNames(window)) if (/^(?:webkit|moz)?RTC/.test(name)) delete window[name];
  for (const name of ["RTCPeerConnection", "webkitRTCPeerConnection"]) fix(window, name, undefined);
  // WebKit gives the app's message object to every frame. It answers nobody without the app's key, and a page has no use
  // for it.
  Reflect.deleteProperty(window, "webkit");
  // The page's scripts carry the nonce, and nothing in the page may read it back: not from an element, not from the
  // record of its change, and not from the report of a broken rule, which holds the whole policy.
  const setNonce = getOwnPropertyDescriptor(HTMLElement.prototype, "nonce").set;
  for (const kind of ["HTMLElement", "SVGElement", "MathMLElement"]) if (window[kind]) delete window[kind].prototype.nonce;
  const [nameIn, valueIn] = ["attributeName", "oldValue"].map((name) => getOwnPropertyDescriptor(MutationRecord.prototype, name).get);
  defineProperty(MutationRecord.prototype, "oldValue", {
    get() {
      return apply(nameIn, this, []) === "nonce" ? null : apply(valueIn, this, []);
    },
  });
  delete window.SecurityPolicyViolationEvent?.prototype.originalPolicy;
  fix(window, "ReportingObserver", undefined);

  // A <link> can open a connection by being there, and an inner frame is a fresh page without this script. So neither is
  // ever made: not by name, not from text, not as a custom element.
  const nameOf = getOwnPropertyDescriptor(Element.prototype, "localName").get;
  const loads = (element) => {
    switch (apply(nameOf, element, [])) {
      case "link": case "iframe": case "frame": case "frameset": case "object": case "embed": case "portal": case "fencedframe": case "base":
        return true;
      default:
        return false;
    }
  };
  const makeNS = Document.prototype.createElementNS;
  for (const name of ["createElement", "createElementNS"]) {
    const make = Document.prototype[name];
    fix(Document.prototype, name, function (...args) {
      const element = apply(make, this, args);
      return loads(element) ? apply(makeNS, this, [XHTML, "div"]) : element;
    });
  }
  // A document is made with its first element in it.
  const makeDocument = DOMImplementation.prototype.createDocument;
  const rootOf = getOwnPropertyDescriptor(Document.prototype, "documentElement").get;
  fix(DOMImplementation.prototype, "createDocument", function (...args) {
    const made = apply(makeDocument, this, args);
    const root = apply(rootOf, made, []);
    if (root && loads(root)) apply(remove, root, []);
    return made;
  });
  const define = CustomElementRegistry.prototype.define;
  fix(CustomElementRegistry.prototype, "define", function (name, constructor) {
    return apply(define, this, [name, constructor]);
  });

  const replace = String.prototype.replace;
  const ARMED = new RegExp(armed, "gi");
  freeze(RegExp.prototype);
  const disarm = (text) => apply(replace, text, [ARMED, "<$1$2x-$3"]);
  // Every string that becomes HTML passes here, where the engine has trusted types.
  window.trustedTypes?.createPolicy("default", { createHTML: disarm, createScript: (text) => text });
  if (!window.trustedTypes) {
    // Elsewhere each way from a string to HTML does it by itself.
    for (const [owner, name] of [[Element.prototype, "innerHTML"], [Element.prototype, "outerHTML"], [ShadowRoot.prototype, "innerHTML"]]) {
      const { get, set } = getOwnPropertyDescriptor(owner, name);
      defineProperty(owner, name, { get, set(text) { apply(set, this, [text === null ? "" : disarm(`${text}`)]); } });
    }
    for (const [owner, name] of [[Element.prototype, "insertAdjacentHTML"], [Range.prototype, "createContextualFragment"], [Document.prototype, "execCommand"]]) {
      const take = owner[name];
      fix(owner, name, function (...args) {
        const last = args.length - 1;
        if (last >= 0) args[last] = disarm(`${args[last]}`);
        return apply(take, this, args);
      });
    }
  }

  const insert = Element.prototype.insertAdjacentHTML;
  for (const name of ["write", "writeln"]) {
    // Two halves of a tag in two calls would each look harmless, so each call is HTML of its own.
    fix(Document.prototype, name, (...text) => apply(insert, document.body ?? document.documentElement, ["beforeend", text.join("")]));
  }
  const parse = DOMParser.prototype.parseFromString;
  fix(DOMParser.prototype, "parseFromString", function (text) {
    return apply(parse, this, [disarm(`${text}`), "text/html"]);
  });
  fix(window, "XSLTProcessor", undefined);
  // Only the ways above turn text into HTML. Newer ones clean it by rules a page can choose, so they go.
  const known = ["innerHTML", "outerHTML", "insertAdjacentHTML", "getHTML"];
  for (const owner of [Element.prototype, ShadowRoot.prototype, Document.prototype, Document]) {
    for (const name of getOwnPropertyNames(owner)) if (/HTML(?:Unsafe)?$|^stream/.test(name) && !known.includes(name)) delete owner[name];
  }

  // The frame has no storage. A page that keeps its state in it still works, for as long as it is shown.
  for (const name of ["localStorage", "sessionStorage"]) {
    const kept = new Map();
    offer(name, {
      getItem: (key) => kept.get(String(key)) ?? null,
      setItem: (key, value) => void kept.set(String(key), String(value)),
      removeItem: (key) => void kept.delete(String(key)),
      clear: () => kept.clear(),
      key: (index) => [...kept.keys()][index] ?? null,
      get length() {
        return kept.size;
      },
    });
  }

  // The policy turns no text into code. A formula that someone types and a handler that a script writes still have to
  // work, so such text becomes a script of its own. A loop in it would have nobody to ask, so that text is refused.
  const create = Document.prototype.createElement;
  const head = document.head;
  /** Comments, strings, templates and patterns, which may say the name of a loop. A pattern counts only where no number
   * can be divided. */
  const NOT_CODE = /\/\*[^]*?\*\/|\/\/.*|'(?:\\[^]|[^'\\\n])*'|"(?:\\[^]|[^"\\\n])*"|`(?:\\[^]|[^`\\])*`|((?:^|[=(,:;!&|?{[]|\breturn)\s*)\/(?![*/])(?:\\.|\[(?:\\.|[^\]\\\n])*\]|[^/\\[\n])+\//g;
  const hasLoop = (code) => {
    let isPlain = true;
    const rest = apply(replace, code, [
      NOT_CODE,
      (part, before) => {
        // What a template works out is code. One inside another is too much for a pattern, so then every word counts.
        const inner = part[0] === "`" ? apply(replace, part, [/\$\{([^{}`]*)\}|\\[^]|[^$\\]+|\$(?!\{)/g, (_, value) => (value === undefined ? "" : `;${value};`)]) : "";
        if (/\$/.test(inner)) isPlain = false;
        return `${before ?? ""} ${inner} `;
      },
    ]);
    // A property may have such a name.
    return /(?:^|[^.\w$])(?:for|while|do)\b(?!\s*:)/.test(isPlain ? rest : code);
  };
  const build = (code) => {
    if (hasLoop(code)) {
      const text = "A loop cannot be made from text here.";
      tell({ text, isRefused: true });
      throw new EvalError(text);
    }
    const made = [];
    defineProperty(window, "draggyMade", { configurable: true, value: (value) => made.push(value) });
    const script = apply(create, document, ["script"]);
    apply(setNonce, script, [nonce]);
    script.text = `draggyMade(${code}\n)`;
    isTrying = true;
    apply(append, head, [script]);
    isTrying = false;
    apply(remove, script, []);
    delete window.draggyMade;
    if (made.length === 0) throw new SyntaxError("This text is not code.");
    return made[0];
  };
  fix(window, "eval", (text) => (typeof text === "string" ? build(`()=>(${text.replace(/[\s;]+$/, "")}\n)`)() : text));
  const FromText = function Function(...parts) {
    const body = parts.pop() ?? "";
    return build(`function anonymous(${parts.join(",")}\n) {\n${body}\n}`);
  };
  for (const name of ["setTimeout", "setInterval"]) {
    const start = window[name];
    offer(name, (run, ...rest) => apply(start, window, [typeof run === "string" ? build(`()=>{${run}\n}`) : run, ...rest]));
  }
  FromText.prototype = Function.prototype;
  defineProperty(Function.prototype, "constructor", { value: FromText, writable: true, configurable: true });
  fix(window, "Function", FromText);

  // Handlers written as attributes do not run either, so they are set as functions. The app has already made those of
  // the page that hold a loop, with the question in it.
  const handlers = new Map();
  defineProperty(window, "draggyHandlers", {
    configurable: true,
    value: (made) => {
      delete window.draggyHandlers;
      for (const [text, run] of made) handlers.set(text, run);
    },
  });
  const handlerOf = (text) => {
    if (!handlers.has(text)) handlers.set(text, build(handler.replace("CODE", () => text)));
    return handlers.get(text);
  };
  const wire = (element) => {
    if (passwordNote && element instanceof HTMLInputElement && element.type === "password") {
      element.type = "text";
      element.placeholder = passwordNote;
    }
    for (const { name, value } of element.attributes) {
      if (!name.startsWith("on") || !(name in element)) continue;
      try {
        element[name] = handlerOf(value);
      } catch {
        // silent-ok: a handler that is not JavaScript does nothing, as in any page.
      }
    }
  };
  new MutationObserver((records) => {
    for (const { type, target, attributeName, addedNodes } of records) {
      if (type === "attributes") {
        if (attributeName.startsWith("on") || attributeName === "type") wire(target);
        continue;
      }
      for (const node of addedNodes) {
        if (!(node instanceof Element)) continue;
        wire(node);
        node.querySelectorAll("*").forEach(wire);
      }
    }
  }).observe(document, { subtree: true, childList: true, attributes: true });

  // As in a browser, a page is quiet until the user presses something in it. That is for calm and no wall: a page that
  // works at it may find a way round. A muted video plays by itself.
  let isQuiet = true;
  const media = HTMLMediaElement.prototype;
  const { play, pause: silence } = media;
  const STARTS = ["play", "playing", "volumechange"];
  const hush = ({ target }) => {
    if (isQuiet && target instanceof HTMLMediaElement && !target.muted) apply(silence, target, []);
  };
  media.play = function () {
    if (!isQuiet || this.muted) return apply(play, this, []);
    return Promise.reject(new DOMException("A sound can start once the page was clicked.", "NotAllowedError"));
  };
  for (const kind of STARTS) window.addEventListener(kind, hush, true);
  const autoplay = getOwnPropertyDescriptor(media, "autoplay");
  defineProperty(media, "autoplay", {
    ...autoplay,
    set(value) {
      apply(autoplay.set, this, [value]);
      // It plays outside the page too, where the window hears nothing of it.
      for (const kind of STARTS) this.addEventListener(kind, hush);
    },
  });
  /** What was started too early, with those who wait for it. It starts with the first press. */
  const early = new Map();
  const sounds = window.AudioContext?.prototype;
  const { resume, suspend, close } = sounds ?? {};
  if (sounds) {
    sounds.resume = function () {
      if (!isQuiet) return apply(resume, this, []);
      return new Promise((done, fail) => early.set(this, [...(early.get(this) ?? []), { done, fail }]));
    };
    sounds.suspend = function () {
      early.delete(this);
      return apply(suspend, this, []);
    };
    sounds.close = function () {
      const error = new DOMException("The context was closed.", "InvalidStateError");
      early.get(this)?.forEach(({ fail }) => fail(error));
      early.delete(this);
      return apply(close, this, []);
    };
  }
  for (const name of ["AudioContext", "webkitAudioContext"]) {
    if (!window[name]) continue;
    const construct = (kind, args, target) => {
      const made = Reflect.construct(kind, args, target);
      if (isQuiet) {
        early.set(made, []);
        apply(suspend, made, []);
      }
      return made;
    };
    offer(name, new Proxy(window[name], { construct }));
  }
  const voice = window.speechSynthesis && Object.getPrototypeOf(window.speechSynthesis);
  const { speak } = voice ?? {};
  if (voice) {
    voice.speak = function (utterance) {
      if (!isQuiet) return apply(speak, this, [utterance]);
      const Refusal = window.SpeechSynthesisErrorEvent ?? Event;
      later(() => utterance.dispatchEvent(new Refusal("error", { utterance, error: "not-allowed" })));
    };
  }
  const allowSound = () => {
    isQuiet = false;
    for (const [context, waiting] of early) {
      apply(resume, context, []).then(
        () => waiting.forEach(({ done }) => done()),
        (error) => waiting.forEach(({ fail }) => fail(error)),
      );
    }
    early.clear();
  };

  // Typing stays in the message box until the user moves into the page: with a press, with Tab or with a screen reader.
  // The engine tells of those while no script runs, and then a microtask gets its turn between two listeners. However a
  // script takes the focus, it still runs at that moment. The app takes the focus back (platform/keepFocus.ts). No key
  // gets through until the user moves in, not even one that was on its way.
  const afterScripts = window.queueMicrotask.bind(window);
  const { preventDefault, stopImmediatePropagation } = Event.prototype;
  const { blur } = HTMLElement.prototype;
  const targetOf = getOwnPropertyDescriptor(Event.prototype, "target").get;
  const activeElementOf = getOwnPropertyDescriptor(Document.prototype, "activeElement").get;
  let isTaken = false;
  let isScriptRunning = false;
  /** The page may answer a press of the user by moving the focus. */
  let isPressed = false;
  /** Hears what the user does, before the page does. */
  const hear = (kinds, run) => {
    for (const kind of kinds) window.addEventListener(kind, (event) => void (event.isTrusted && run(event)), true);
  };
  const ofWindow = (run) => (event) => void (apply(targetOf, event, []) === window && run());
  const press = () => {
    isTaken = false;
    isPressed = true;
    later(() => void (isPressed = false));
    allowSound();
  };
  hear(["focus", "click"], () => {
    isScriptRunning = true;
    afterScripts(() => void (isScriptRunning = false));
  });
  hear(["pointerdown", "mousedown"], press);
  // A screen reader sends only the click. One that a script makes on a label may look the same.
  hear(["click"], () => void (isScriptRunning || press()));
  hear(["focus"], ofWindow(() => {
    isTaken = isScriptRunning && !isPressed;
    if (isTaken) app.postMessage({ type: "focusTaken" }, "*");
  }));
  // Text of an input method can't be stopped, so no field may wait for it.
  hear(["focus", "focusin"], () => {
    if (!isTaken) return;
    try {
      apply(blur, apply(activeElementOf, document, []), []);
    } catch {
      // silent-ok: nothing has the focus, or a shape of a picture, which takes no text.
    }
  });
  hear(["keydown"], () => void (isTaken || allowSound()));
  hear(["keydown", "keypress", "keyup", "beforeinput", "compositionstart", "compositionupdate", "compositionend", "paste"], (event) => {
    if (!isTaken) return;
    apply(stopImmediatePropagation, event, []);
    apply(preventDefault, event, []);
  });
  // Many pages call this one as they load, so it does not get that far.
  for (const kind of [HTMLElement, SVGElement]) {
    const focus = kind.prototype.focus;
    fix(kind.prototype, "focus", function (...args) {
      if (isPressed || (!isTaken && document.hasFocus())) apply(focus, this, args);
    });
  }
  offer("focus", () => {});

  window.addEventListener(
    "click",
    (event) => {
      const link = event.target instanceof Element ? event.target.closest("a[href], area[href]") : null;
      if (!link) return;
      // A link may only move within the page: anywhere else the frame would end up empty.
      event.preventDefault();
      const href = link.getAttribute("href");
      if (href.startsWith("#") && href.length > 1) document.getElementById(decodeURIComponent(href.slice(1)))?.scrollIntoView();
    },
    true,
  );
  // The sandbox drops a form before its submit event, and a page's own handler waits for that event.
  window.addEventListener("click", (event) => {
    const button = event.target instanceof Element ? event.target.closest("button, input") : null;
    const form = button?.form;
    if (!form || button.type !== "submit" || event.defaultPrevented) return;
    event.preventDefault();
    if (button.formNoValidate || form.noValidate || form.reportValidity()) {
      form.dispatchEvent(new SubmitEvent("submit", { bubbles: true, cancelable: true, submitter: button }));
    }
  });

  const sheet = document.getElementById("draggy-look");
  /** Red, green and blue up to 255, and how solid it is. A mixed colour is given in shares of 1. */
  const numbers = (color) => {
    const [, name] = /^(rgba?\(|color\(srgb )/.exec(color) ?? [];
    if (!name) return null;
    const parts = (color.slice(name.length).match(/[\d.]+(?:e-?\d+)?/g) ?? []).map(Number);
    return name[0] === "r" ? parts : parts.map((part, index) => (index < 3 ? part * 255 : part));
  };
  const light = ([r, g, b]) => {
    const part = (value) => ((value /= 255) <= 0.04 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4);
    return 0.2126 * part(r) + 0.7152 * part(g) + 0.0722 * part(b);
  };
  const contrast = (a, b) => {
    const [low, high] = [light(a), light(b)].sort((x, y) => x - y);
    return (high + 0.05) / (low + 0.05);
  };
  /** The solid colour behind an element, or null when a picture or a gradient is there. */
  const behind = (element) => {
    for (let at = element; at; at = at.parentElement) {
      const style = getComputedStyle(at);
      if (style.backgroundImage !== "none") return null;
      const color = numbers(style.backgroundColor);
      if (color && (color[3] ?? 1) > 0.5) return color;
    }
    return null;
  };
  const SHAPES = "svg text, svg path, svg line, svg polyline, svg polygon, svg rect, svg circle, svg ellipse";
  const LOOKED_AT = 400;
  /** Whether some text, or a drawing on a dark page, has nearly the colour of what is behind it. */
  const unreadable = (dark, least = 1.7) => {
    const hidden = (element, color) => {
      const paint = numbers(color);
      const strength = paint?.[3] ?? 1;
      // A page may want faint text. The look's own colours must not make any.
      if (!paint || (strength <= 0.5 && least < EASY)) return false;
      const back = behind(element);
      return back !== null && contrast(back.map((part, index) => part + (paint[index] - part) * strength), back) < least;
    };
    const texts = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let seen = 0; seen < LOOKED_AT && texts.nextNode(); seen += 1) {
      const element = texts.currentNode.parentElement;
      if (!element || !texts.currentNode.data.trim() || element.closest("script, style, svg") || !element.getClientRects().length) continue;
      if (hidden(element, getComputedStyle(element).color)) return true;
    }
    if (!dark) return false;
    return [...document.querySelectorAll(SHAPES)].slice(0, LOOKED_AT).some((shape) => {
      const { fill, stroke } = getComputedStyle(shape);
      // A line has the default fill too, which nobody sees.
      return hidden(shape.closest("svg"), fill === "none" || shape.localName === "line" ? stroke : fill);
    });
  };
  const VARIABLES = /^:where\(:root\)\{([^}]*)\}/;
  const OWN_COLOURS = /--(?:canvas|surface|raised|text|muted|line|accent|series-\d)\s*:/;
  const EASY = 2.2;
  /** A colour on its way to another one would be read as the old one. */
  const AT_ONCE = "*{transition:none!important}";
  let current = looks;
  // A page with a light or dark background of its own gets fields and buttons that go with it. Most pages are written for
  // black text on white. One that cannot be read in its colours gets the other ones.
  const paint = () => {
    const order = [...current];
    sheet.textContent = order[0].css + AT_ONCE;
    const { backgroundColor, backgroundImage } = getComputedStyle(document.body);
    const paper = numbers(backgroundColor) ?? [0, 0, 0, 0];
    const isCard = backgroundImage !== "none" || (paper[3] ?? 1) > 0;
    // White and black text are read equally well at 0.18.
    if (order.length > 1 && backgroundImage === "none" && (paper[3] ?? 1) > 0.5 && light(paper) < 0.18 !== order[0].dark) order.reverse();
    let shown = "";
    const set = (look, css = look.css) => {
      shown = css + ((isCard && look.card) || "");
      sheet.textContent = shown + AT_ONCE;
    };
    const chosen = [...order, order[0]].find((look) => (set(look), !unreadable(look.dark))) ?? order[0];
    // A page may give the look's colours other values and mix up text and background. It gets ours after all, but only if
    // that makes all of it easy to read.
    const isMixedUp = [...document.querySelectorAll("style")].some((style) => style !== sheet && OWN_COLOURS.test(style.textContent));
    if (isMixedUp && unreadable(chosen.dark, EASY) && !order.some((look) => (set(look, look.css.replace(VARIABLES, (_, all) => `html,body{${all.replace(/;|$/g, "!important;")}}`)), !unreadable(look.dark, EASY)))) set(chosen);
    sheet.textContent = shown;
  };

  /** The height of the window that the page's scripts are told, while it is not the frame's. */
  let kept = 0;
  let hasRead = false;
  const { get: frameHeight = () => innerHeight } = getOwnPropertyDescriptor(window, "innerHeight");
  for (const [owner, name, home] of [[window, "innerHeight", window], [document.documentElement, "clientHeight", Element.prototype], [window.visualViewport, "height", window.VisualViewport?.prototype]]) {
    const own = owner && getOwnPropertyDescriptor(home, name);
    if (!own?.get) continue;
    defineProperty(owner, name, {
      configurable: true,
      set: own.set,
      get() {
        hasRead = true;
        return kept || apply(own.get, owner, []);
      },
    });
  }
  const { dispatchEvent } = EventTarget.prototype;
  const Notice = Event;
  let isTelling = false;
  const tellWindow = (height) => {
    kept = height;
    isTelling = true;
    apply(dispatchEvent, window, [new Notice("resize")]);
    isTelling = false;
  };
  /** The bar for scrolling takes width, and its lines more height than they need in a frame that fits. */
  const pageHeight = () => {
    const root = document.documentElement;
    const { overflow } = root.style;
    root.style.overflow = "hidden";
    const height = root.scrollHeight;
    root.style.overflow = overflow;
    return height;
  };

  /** A script may draw again only when the window has rested. */
  const LATE_ANSWER = 600;
  let isWaiting = false;
  let mayKeep = true;
  /** What the page asked for last, and how tall its frame was then. */
  let asked = 0;
  let stood = 0;
  let over = 0;
  let settled = false;
  let width = 0;

  /** Keeps the window as it was when the page was measured, first for its styles, then for its scripts. Gives the height
   * of the page after that. */
  const keepWindow = (frame) => {
    draggyPage.holdWindow(document, stood);
    const height = pageHeight();
    if (height <= frame || !hasRead || !mayKeep) return height;
    mayKeep = false;
    tellWindow(stood);
    const next = pageHeight();
    if (next < height) return next;
    if (height - asked !== frame - stood) {
      // It grew by itself.
      tellWindow(0);
      return pageHeight();
    }
    isWaiting = true;
    later(() => {
      if (!isWaiting) return;
      isWaiting = false;
      tellWindow(0);
      report();
    }, LATE_ANSWER);
    return frame;
  };

  const report = () => {
    const frame = apply(frameHeight, window, []);
    // On a busy computer the page can be loaded before its frame has a size. Its own height is not known until then.
    if (isTelling || !innerWidth || !frame) return;
    const isSameWidth = innerWidth === width;
    width = innerWidth;
    draggyPage.fitTables(document);
    const root = document.documentElement;
    let height = 0;
    if (root.scrollHeight > frame) {
      if (isWaiting) return;
      height = pageHeight();
      // It got what it asked for and is taller again, as its window is.
      if (settled && frame > stood && height > asked) {
        height = keepWindow(frame);
        if (height <= frame) {
          over = 0;
          return;
        }
      }
      // What could not be kept stays cut.
      if (settled && height - frame === over) return;
    } else {
      isWaiting = false;
      // Only the first report for a width may ask for less room, or a page sized by its frame would shrink to nothing.
      if (settled && isSameWidth) {
        over = 0;
        return;
      }
      // A page whose window is kept has room below that is not its own.
      const room = root.style.paddingBottom ? parseFloat(getComputedStyle(root).paddingBottom) : 0;
      height = root.getBoundingClientRect().height - room;
      for (const element of [document.body, ...document.body.querySelectorAll("*")].slice(0, 2000)) {
        height = Math.max(height, element.getBoundingClientRect().bottom + scrollY);
      }
      height = Math.min(frame, height);
    }
    if (!height) return;
    over = Math.max(0, height - frame);
    settled = true;
    asked = Math.ceil(height);
    stood = frame;
    hasRead = false;
    app.postMessage({ type: "resize", height: asked }, "*");
  };

  window.addEventListener("message", (event) => {
    if (event.source !== app || event.data?.type !== "looks") return;
    current = event.data.looks;
    paint();
  });
  window.addEventListener("load", () => {
    paint();
    report();
    new ResizeObserver(report).observe(document.documentElement);
    new ResizeObserver(report).observe(document.body);
    window.addEventListener("resize", report);
    // Once more for a page that draws itself after loading.
    setTimeout(paint, 400);
  });
  document.currentScript.remove();
}
