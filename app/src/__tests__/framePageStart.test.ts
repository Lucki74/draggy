import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { guardScript, HANDLER } from "../chat/drawing/loopGuard";
import FIT from "../chat/drawing/fit.ts?page";
import { ARMED } from "../chat/framePage";
import START from "../chat/framePageStart.js?raw";

/** What the first script of a framed page does for the page's own ones, run in a page. The walls around it are the web
 * view's, so they are checked in a real one. */

interface OpenPage {
  window: Window & Record<string, unknown>;
}
type Listen = (event: { isTrusted: boolean }) => void;
/** The package brings no types. */
const { JSDOM, VirtualConsole } = (await import("jsdom" as string)) as {
  JSDOM: new (html: string, options: object) => OpenPage;
  VirtualConsole: new () => object;
};
/** What jsdom keeps behind an object. Only there can an event become one of the user's own. */
const { implForWrapper: behind } = (await import("jsdom/lib/generated/idl/webidl2js-api.js" as string)) as {
  implForWrapper: (thing: object) => { isTrusted: boolean; _dispatch: (event: unknown) => void };
};
const pages: OpenPage[] = [];

interface Told {
  type: string;
  text?: string;
  isSlow?: boolean;
  isRefused?: boolean;
}

/** A value as code for a script in a page, as framePage.ts writes it. */
const inScript = (value: unknown) => JSON.stringify(value).replace(/</g, "\\u003c");

/** A page with the start script, and what it told the app. */
function open(body: string, setup: Record<string, unknown> = {}, extra: Record<string, unknown> = {}, prepare?: (page: typeof globalThis) => void) {
  const told: Told[] = [];
  const heard: [string, Listen][] = [];
  const settings = inScript({ looks: [{ dark: false, css: "" }], armed: ARMED, handler: HANDLER, ...setup });
  const page = new JSDOM(`<!doctype html><head><style id="draggy-look"></style><script nonce="n1">(() => {${FIT}\n${START}\nstartFramePage(${settings});})()</script></head><body>${body}</body>`, {
    runScripts: "dangerously",
    pretendToBeVisual: true,
    virtualConsole: new VirtualConsole(),
    beforeParse(window: Window) {
      const { Event } = window as unknown as { Event: typeof globalThis.Event };
      class SecurityPolicyViolationEvent extends Event {
        get originalPolicy() {
          return "script-src 'nonce-n1'";
        }
      }
      Object.assign(window, { SecurityPolicyViolationEvent, ReportingObserver: class {}, MessageChannel, ResizeObserver: class { observe() {} } }, extra);
      prepare?.(window as unknown as typeof globalThis);
      // jsdom plays nothing, so an element only notes what it was told.
      Object.assign((window as unknown as typeof globalThis).HTMLMediaElement.prototype, {
        async play(this: HTMLElement) { this.dataset.sound = "on"; },
        pause(this: HTMLElement) { this.dataset.sound = "off"; },
      });
      const listen = window.addEventListener.bind(window) as (kind: string, run: unknown, ...rest: unknown[]) => void;
      window.addEventListener = (kind: string, run: unknown, ...rest: unknown[]) => {
        heard.push([kind, run as Listen]);
        listen(kind, run, ...rest);
      };
      // The policy keeps a timer from running text.
      for (const name of ["setTimeout", "setInterval"] as const) {
        const start = window[name] as (run: unknown, ...rest: unknown[]) => number;
        window[name] = ((run: unknown, ...rest: unknown[]) => (typeof run === "string" ? 0 : start(run, ...rest))) as never;
      }
      // The app is the page's own window here.
      window.postMessage = (message: Told) => void told.push(message);
    },
  });
  pages.push(page);
  /** A press of the user's own, which no script here can make. */
  const press = (isTrusted = true) => heard.filter(([kind]) => kind === "pointerdown").forEach(([, run]) => run({ isTrusted }));
  return { told, press, window: page.window, troubles: () => told.filter((message) => message.type === "trouble") };
}
const script = (code: string) => `<script>${guardScript(code)}</script>`;
/** Once the page has loaded. */
const late = (code: string) => script(`addEventListener("load", () => setTimeout(() => { ${code} }, 20))`);
const busy = (ms: number) => `const end = Date.now() + ${ms}; while (Date.now() < end) {}`;
const soon = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms));

beforeAll(() => expect(START).toContain("function startFramePage("));
afterEach(() => pages.splice(0).forEach((page) => page.window.close()));

describe("a script that never pauses", () => {
  it("is stopped after about three seconds while the page loads, told once, and may not start again", async () => {
    const begin = performance.now();
    const { window, troubles } = open(`<p id="kept">drawn</p>${script("var n = 0; setInterval(() => { n += 1 }, 5); while (true) {}")}`);
    const ms = performance.now() - begin;
    expect(ms).toBeGreaterThan(2900);
    expect(ms).toBeLessThan(9000);
    expect(troubles()).toEqual([{ type: "trouble", isSlow: true }]);
    await soon(60);
    expect(window.n).toBe(0);
    expect(window.document.getElementById("kept")?.textContent).toBe("drawn");
    expect(troubles()).toHaveLength(1);
  });

  it.each([
    ["calls itself again and again", "const count = (n) => n === 0 ? 1 : count(n - 1) + count(n - 1); count(60)"],
    ["catches every error on its way", "while (true) { try { while (true) {} } catch {} }"],
  ])("is stopped after about a second once the page has loaded, when it %s", async (_, code) => {
    const { window, troubles } = open(late(`window.began = Date.now(); ${code}`));
    await vi.waitFor(() => expect(troubles()).toEqual([{ type: "trouble", isSlow: true }]), 9000);
    expect(Date.now() - Number(window.began)).toBeLessThan(2900);
  });

  it("may take two seconds for its first picture", () => {
    const { window, troubles } = open(script(`${busy(2000)}; var done = true`));
    expect(troubles()).toEqual([]);
    expect(window.done).toBe(true);
  });

  it("is stopped soon when each of its steps takes long", async () => {
    const { window, troubles } = open(`<script>function wait() { ${busy(400)} }</script>${late("window.began = Date.now(); while (true) wait()")}`);
    await vi.waitFor(() => expect(troubles()).toHaveLength(1), 9000);
    expect(Date.now() - Number(window.began)).toBeLessThan(2500);
  });

  it("is told even after an error, and starts afresh with what the user does next, not with what the page does", async () => {
    const { window, press, troubles } = open(`<script>missing()</script>${script("var n = 0; function add() { n += 1 }")}${late("while (true) {}")}`);
    await vi.waitFor(() => expect(troubles()).toHaveLength(2), 9000);
    expect(troubles()[1]).toEqual({ type: "trouble", isSlow: true });
    const add = window.add as () => void;
    expect(add).toThrow("Stopped");
    press(false);
    expect(add).toThrow("Stopped");
    press();
    add();
    expect(window.n).toBe(1);
  });

  it("goes on for as long as it likes when it pauses", async () => {
    const { window, troubles } = open(
      script(`var turns = 0, frames = 0;
const busy = (ms) => { const end = Date.now() + ms; while (Date.now() < end) {} };
(async () => { while (true) { busy(20); turns++; await new Promise((go) => setTimeout(go)) } })();
const frame = () => { busy(20); frames++; requestAnimationFrame(frame) }; frame()`),
    );
    await soon(2600);
    expect(troubles()).toEqual([]);
    expect(Number(window.turns)).toBeGreaterThan(20);
    expect(Number(window.frames)).toBeGreaterThan(20);
  });
});

describe("errors of a page", () => {
  it("are told, the first one only, and the page goes on", () => {
    const { window, troubles } = open("<script>missing()</script><script>alsoMissing()</script><script>var after = 1</script>");
    expect(troubles()).toEqual([{ type: "trouble", text: expect.stringContaining("missing is not defined") }]);
    expect(window.after).toBe(1);
  });

  it("are told without what the guard put into the code an engine quotes", async () => {
    const code = "el.onclick = () => a.b; const c = [1].map(n => n + d); function go() { for (;;) x() }";
    const { window, troubles } = open("<p>x</p>");
    const quoted = guardScript(code)!;
    window.dispatchEvent(new (window as unknown as typeof globalThis).ErrorEvent("error", { message: `null is not an object (evaluating '${quoted}')` }));
    const [{ text }] = troubles() as { text: string }[];
    expect(text).not.toMatch(/draggy|catch/);
    expect(text).toContain("el.onclick = () => a.b;");
    expect(text).toContain("[1].map(n => n + d)");
  });

  it("are told in full where the engine hides them, and a note that hides nothing is not an error", async () => {
    const hide = `<script>addEventListener("error", (event) => {}, true)</script>`;
    const { window, troubles } = open(`${hide}${script("function go() { return null.price }\ntry { go() } catch {}")}`);
    const fail = (code: string) => {
      const event = new (window as unknown as typeof globalThis).ErrorEvent("error", { message: "Script error." });
      try {
        (window as unknown as { go(): void }).go();
      } catch {
        if (code === "now") window.dispatchEvent(event);
        else setTimeout(() => window.dispatchEvent(event));
      }
    };
    fail("now");
    expect(troubles()).toEqual([{ type: "trouble", text: expect.stringContaining("price") }]);
    const other = open(script("function go() { return null.price }\ntry { go() } catch {}"));
    await soon();
    other.window.dispatchEvent(new (other.window as unknown as typeof globalThis).ErrorEvent("error", { message: "Script error." }));
    expect(other.troubles()).toEqual([]);
  });
});

describe("the height of a page", () => {
  it("is told once its frame has a size, and again when that gets another width", async () => {
    const watchers: (() => void)[] = [];
    class ResizeObserver {
      constructor(run: () => void) {
        watchers.push(run);
      }
      observe() {}
    }
    const { window, told } = open("<p>x</p>", {}, { ResizeObserver, innerWidth: 0, innerHeight: 0 });
    let height = 1721;
    const root = window.document.documentElement;
    // The bar for scrolling makes the page narrower, and one of its lines breaks.
    const isNarrower = () => height > window.innerHeight && root.style.overflow !== "hidden";
    Object.defineProperty(root, "scrollHeight", { get: () => Math.max(height + (isNarrower() ? 22 : 0), window.innerHeight) });
    root.getBoundingClientRect = () => ({ height }) as DOMRect;
    const heights = () => told.filter(({ type }) => type === "resize").map((message) => (message as { height?: number }).height);
    const size = (innerWidth: number, own: number, innerHeight = 320) => {
      height = own;
      Object.assign(window, { innerWidth, innerHeight });
      watchers.forEach((run) => run());
    };
    await soon(50);
    expect(watchers.length).toBeGreaterThan(0);
    expect(heights()).toEqual([]);
    size(600, 0);
    expect(heights()).toEqual([]);
    size(600, 446);
    expect(heights()).toEqual([446]);
    size(100, 1721, 446);
    expect(heights().at(-1)).toBe(1721);
    size(600, 446, 1721);
    expect(heights().at(-1)).toBe(446);
  });

  /** A page in a frame that gets each height it asks for. `tall` is the page's own height. */
  const inFrame = async (code: string, tall: (page: OpenPage["window"]) => number) => {
    let frame = 320;
    const { window, told } = open(script(code), {}, {}, (page) => Object.defineProperty(page, "innerHeight", { configurable: true, get: () => frame }));
    Object.defineProperty(window.document.documentElement, "scrollHeight", { get: () => Math.max(frame, tall(window)) });
    const asked = () => told.filter(({ type }) => type === "resize").map((message) => (message as { height?: number }).height!);
    const grant = () => {
      for (let turn = 0; turn < 20 && asked().length && frame !== asked().at(-1); turn++) {
        frame = asked().at(-1)!;
        window.dispatchEvent(new (window as unknown as typeof globalThis).Event("resize"));
      }
    };
    await soon(50);
    grant();
    return { window, asked, grant, frame: () => frame };
  };

  it("has room for a scene that a script makes as tall as the window, and for what stands around it", async () => {
    const draws = "var scene = innerHeight; function draw() { scene = innerHeight }";
    const atOnce = await inFrame(`${draws} addEventListener("resize", draw)`, ({ scene }) => Number(scene) + 98);
    expect([atOnce.frame(), atOnce.window.scene]).toEqual([418, 320]);

    const rested = await inFrame(`${draws} var wait; addEventListener("resize", () => { clearTimeout(wait); wait = setTimeout(() => { draw(); told() }, 20) })`, ({ scene }) => Number(scene) + 98);
    // What the engine's watcher of sizes does.
    rested.window.told = () => rested.window.dispatchEvent(new (rested.window as unknown as typeof globalThis).Event("resize"));
    rested.grant();
    await soon(120);
    rested.grant();
    expect([rested.frame(), rested.window.scene]).toEqual([418, 320]);
  });

  it("follows a list that gets longer by as much with each press", async () => {
    const list = await inFrame("var rows = 4; addEventListener('resize', () => {})", ({ rows }) => Number(rows) * 110);
    for (const rows of [5, 6, 7]) {
      list.window.rows = rows;
      list.window.dispatchEvent(new (list.window as unknown as typeof globalThis).Event("resize"));
      list.grant();
      expect(list.frame()).toBe(rows * 110);
    }
  });
});

describe("code made from text", () => {
  it("still works for a formula and a sum", () => {
    const { window, troubles } = open(
      `<script>var f = new Function("x", "with (Math) { return (sin(x) + x ** 2) }"); var sum = eval("2 * (3 + 4);"); var data = eval('({"a":[1]})'); var made = f instanceof Function; var root = Function("return this")() === window</script>`,
    );
    const { f, sum, data, made, root } = window as unknown as { f: (x: number) => number; sum: number; data: unknown; made: boolean; root: boolean };
    expect(f(2)).toBeCloseTo(Math.sin(2) + 4);
    expect([sum, data, made, root]).toEqual([14, { a: [1] }, true, true]);
    expect(troubles()).toEqual([]);
  });

  it("gives the page an error it can catch, and tells nobody, when the text is not code", () => {
    const { window, troubles } = open("<script>var name1; try { eval('2 +') } catch (error) { name1 = error.name }</script>");
    expect(window.name1).toBe("SyntaxError");
    expect(troubles()).toEqual([]);
  });

  it("holds no loop, but may say the word", () => {
    const { window, troubles } = open(`<script>var said = eval("'wait for me'"); var failed; try { Function("while (true) {}")() } catch (error) { failed = error.name }</script>`);
    expect([window.said, window.failed]).toEqual(["wait for me", "EvalError"]);
    expect(troubles()).toEqual([{ type: "trouble", text: "A loop cannot be made from text here.", isRefused: true }]);
  });

  it.each([
    ["a template", "`wait for it`.length", 11],
    ["a template with a sum in it", "`do ${1 + 1} for ${'x'}`.length", 10],
    ["a property", "({ for: 1, while: 2 }).for", 1],
    ["a property of something", "[{ do: 5 }][0].do", 5],
    ["a comment", "/* do it */ 7 // for now", 7],
    ["a pattern", "('for'.match(/for|[/]while/) || []).length", 1],
  ])("may say the word in %s", (_, code, value) => {
    const { window, troubles } = open(`<script>var said = eval(${inScript(code)})</script>`);
    expect(troubles()).toEqual([]);
    expect(window.said).toBe(value);
  });

  it.each([
    ["in a template", "`${(() => { while (true) {} })()}`"],
    ["in a template in another one", "`${`a` + (() => { while (true) {} })() + `b`}`"],
    ["behind a division", "4 / 2; for (;;) {} 4 / 2"],
    ["behind a string", "'it\\'s'; do {} while (true)"],
  ])("finds the loop %s", (_, code) => {
    const { window, troubles } = open(`<script>var failed; try { Function(${inScript(code)}) } catch (error) { failed = error.name }</script>`);
    expect(window.failed).toBe("EvalError");
    expect(troubles()).toHaveLength(1);
  });

  it("is told when a button written later holds a loop, and runs when it only says the word", async () => {
    const { window, troubles } = open(`<ul></ul><script>var said; function say(text) { said = text }</script>`);
    window.document.querySelector("ul")!.innerHTML = '<li><button onclick="say(`wait for it`)">a</button></li>';
    await soon();
    window.document.querySelector("button")!.click();
    expect(window.said).toBe("wait for it");
    expect(troubles()).toEqual([]);
    window.document.querySelector("ul")!.innerHTML = '<li><button onclick="for (;;) say(1)">a</button></li>';
    await soon();
    expect(troubles()).toHaveLength(1);
  });

  it.each(["setTimeout", "setInterval"])("may be renamed: %s", (name) => {
    expect(Object.getOwnPropertyDescriptor(open("").window, name)).toMatchObject({ configurable: true, writable: true });
  });

  it("runs after a while, and again and again", async () => {
    const { window } = open(`<script>var n = 0, once = 0; setTimeout("once += 1"); var timer = setInterval("n += 1; if (n === 3) clearInterval(timer)", 2); setTimeout((by) => { once += by }, 0, 10)</script>`);
    await vi.waitFor(() => expect([window.n, window.once]).toEqual([3, 11]), 9000);
  });

  it("runs handlers in the page, handlers written later, and those the app has made", async () => {
    const made = `<script>draggyHandlers([["for (const a of [1, 2]) add(a)", ${guardScript(`(${HANDLER.replace("CODE", () => "for (const a of [1, 2]) add(a)")})`, "expression")}]])</script>`;
    const { window } = open(`${made}<script>var total = 0; function add(n) { total += n }</script>
<button id="a" onclick="add(10)">a</button><button id="b" onclick="for (const a of [1, 2]) add(a)">b</button><ul></ul>`);
    window.document.querySelector("ul")!.innerHTML = `<li><button id="c" value="5" onclick="add(+this.value)">c</button></li>`;
    await soon();
    for (const id of ["a", "b", "c"]) window.document.getElementById(id)!.click();
    expect(window.total).toBe(18);
  });
});

/** In a web view a script that takes the focus still runs when the focus arrives. A press of the user, Tab and a screen
 * reader move it while no script runs. */
describe("the focus and the sound of a page", () => {
  /** A page with a field that writes down each key it hears. */
  function openPage(code = "", extra: Record<string, unknown> = {}) {
    // A web view gives a microtask its turn between two listeners when no script runs, and jsdom never does.
    let isScriptRunning = false;
    const queueMicrotask = (run: () => void) => void (isScriptRunning ? Promise.resolve().then(run) : run());
    const body = `<input id="field">${script(`var keys = ""; ${code}; addEventListener("keydown", (event) => { keys += event.key }, true)`)}`;
    const { window, told } = open(body, {}, { queueMicrotask, ...extra });
    const field = window.document.getElementById("field") as HTMLInputElement;
    const make = window as unknown as typeof globalThis;
    const happen = (event: Event, at: object) => {
      const own = behind(event);
      own.isTrusted = true;
      behind(at)._dispatch(own);
      return event;
    };
    const during = (byScript: boolean, event: Event, at: object) => {
      isScriptRunning = byScript;
      happen(event, at);
      isScriptRunning = false;
    };
    const arrive = (byScript: boolean) => during(byScript, new make.Event("focus"), window);
    return {
      window,
      userMovesIn: () => arrive(false),
      scriptTakesIt: () => arrive(true),
      userPresses: (kind: string) => happen(new make.MouseEvent(kind, { bubbles: true }), field),
      scriptClicks: () => during(true, new make.MouseEvent("click", { bubbles: true }), field),
      type: (key: string) => happen(new make.KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }), field),
      set: () => happen(new make.Event("input", { bubbles: true }), field),
      taken: () => told.filter(({ type }) => type === "focusTaken").length,
    };
  }

  it("brings it the keys when the user moves in", () => {
    const { window, userMovesIn, type, taken } = openPage();
    userMovesIn();
    expect(type("a").defaultPrevented).toBe(false);
    expect(window.keys).toBe("a");
    expect(taken()).toBe(0);
  });

  it("brings it no key when a script has taken it, not even one on its way, until the user moves in", () => {
    const { window, scriptTakesIt, userMovesIn, type, taken } = openPage();
    scriptTakesIt();
    expect(type("a").defaultPrevented).toBe(true);
    expect(taken()).toBe(1);
    window.dispatchEvent(new (window as unknown as typeof globalThis).Event("blur"));
    type("b");
    expect(window.keys).toBe("");
    userMovesIn();
    type("c");
    expect(window.keys).toBe("c");
  });

  it("may be elsewhere while a screen reader sets a control of the page", () => {
    const { window, scriptTakesIt, set } = openPage(`var heard = 0; addEventListener("input", () => { heard += 1 })`);
    scriptTakesIt();
    set();
    expect(window.heard).toBe(1);
  });

  it.each(["pointerdown", "mousedown", "click"])("may be moved by the page in answer to a %s of the user, and only then", async (kind) => {
    const { window, userPresses, scriptTakesIt, type, taken } = openPage();
    userPresses(kind);
    scriptTakesIt();
    type("a");
    expect(window.keys).toBe("a");
    await soon(20);
    scriptTakesIt();
    type("b");
    expect(window.keys).toBe("a");
    expect(taken()).toBe(1);
  });

  it("may not be moved in answer to a click that a script made", () => {
    const { window, scriptClicks, scriptTakesIt, type, taken } = openPage();
    scriptClicks();
    scriptTakesIt();
    type("a");
    expect(window.keys).toBe("");
    expect(taken()).toBe(1);
  });

  it("leaves no field waiting for text when a script has taken it", async () => {
    const { window, userPresses, scriptTakesIt } = openPage();
    const field = window.document.getElementById("field") as HTMLInputElement;
    userPresses("pointerdown");
    field.focus();
    expect(window.document.activeElement).toBe(field);
    await soon(20);
    scriptTakesIt();
    expect(window.document.activeElement).toBe(window.document.body);
    field.focus();
    expect(window.document.activeElement).toBe(window.document.body);
  });

  it("may be taken by a shape of a picture without an error", async () => {
    const { window, userPresses, scriptTakesIt, taken } = openPage(`
      document.body.insertAdjacentHTML("beforeend", '<svg id="shape" tabindex="0"></svg>'); var errors = 0; addEventListener("error", () => errors++)`);
    const shape = window.document.getElementById("shape") as unknown as SVGElement;
    userPresses("pointerdown");
    shape.focus();
    expect(window.document.activeElement).toBe(shape);
    await soon(20);
    scriptTakesIt();
    expect(taken()).toBe(1);
    expect(window.errors).toBe(0);
  });

  it("is guarded in a page that replaces what the guard is made of", () => {
    const { window, scriptTakesIt, type, taken } = openPage(`
      for (const name of ["stopImmediatePropagation", "preventDefault"]) Event.prototype[name] = () => {};
      Object.defineProperty(Event.prototype, "target", { get: () => document.body });
      window.queueMicrotask = (run) => run();`);
    scriptTakesIt();
    expect(type("a").defaultPrevented).toBe(true);
    expect(window.keys).toBe("");
    expect(taken()).toBe(1);
  });

  describe("before anyone has pressed something in it", () => {
    const openWithSound = () => {
      class AudioContext {
        state = "running";
        async resume() {
          if (this.state === "closed") throw new DOMException("Closed", "InvalidStateError");
          this.state = "running";
        }
        async suspend() { this.state = "suspended"; }
        async close() { this.state = "closed"; }
      }
      return openPage(`var tone = new AudioContext(), own = new AudioContext(), silent = new AudioContext(), hasStarted = false;
        own.suspend(); tone.resume().then(() => { hasStarted = true }, () => {}); function another() { return new AudioContext() }`, { AudioContext });
    };

    /** The engine starts an element by itself and then says so. */
    const startByItself = ({ window }: ReturnType<typeof openPage>, element: HTMLElement) => {
      element.dataset.sound = "on";
      element.dispatchEvent(new (window as unknown as typeof globalThis).Event("play"));
      return element.dataset.sound;
    };

    it("lets no script play a sound, not even with a click of its own", async () => {
      const page = openWithSound();
      const audio = page.window.document.createElement("audio");
      page.scriptClicks();
      await expect(audio.play()).rejects.toMatchObject({ name: "NotAllowedError" });
      expect(audio.dataset.sound).toBeUndefined();
      expect(page.window.tone).toMatchObject({ state: "suspended" });
      expect(page.window.hasStarted).toBe(false);
    });

    it("silences what plays by itself, unless it is muted", () => {
      const page = openPage();
      const { document } = page.window;
      const [inPage, muted, outside] = [document.createElement("audio"), document.createElement("video"), document.createElement("audio")];
      muted.muted = true;
      document.body.append(inPage, muted);
      outside.autoplay = true;
      expect([inPage, muted, outside].map((element) => startByItself(page, element))).toEqual(["off", "on", "off"]);
      muted.muted = false;
      muted.dispatchEvent(new (page.window as unknown as typeof globalThis).Event("volumechange"));
      expect(muted.dataset.sound).toBe("off");
    });

    it.each(["pointerdown", "click", "a key"])("starts the sound with the first press (%s) of the user", async (kind) => {
      const page = openWithSound();
      if (kind === "a key") {
        page.userMovesIn();
        page.type("Enter");
      } else page.userPresses(kind);
      const audio = page.window.document.createElement("audio");
      await audio.play();
      await soon();
      expect(startByItself(page, audio)).toBe("on");
      expect(page.window.tone).toMatchObject({ state: "running" });
      expect(page.window.hasStarted).toBe(true);
      expect(page.window.own).toMatchObject({ state: "suspended" });
      expect((page.window.another as () => object)()).toMatchObject({ state: "running" });
    });

    it("tells those who wait for a sound that was closed", async () => {
      const page = openWithSound();
      const refused: unknown[] = [];
      const note = (reason: unknown) => void refused.push(reason);
      process.on("unhandledRejection", note);
      const { tone, silent } = page.window as unknown as Record<"tone" | "silent", AudioContext>;
      const waiting = expect(tone.resume()).rejects.toMatchObject({ name: "InvalidStateError" });
      // The one nobody waits for is closed as well.
      await Promise.all([tone.close(), silent.close()]);
      page.userPresses("pointerdown");
      await waiting;
      await soon(20);
      process.off("unhandledRejection", note);
      expect(refused).toEqual([]);
      expect(tone.state).toBe("closed");
    });

    it("says nothing aloud and tells the page so, until the user presses something", async () => {
      const spoken: unknown[] = [];
      class SpeechSynthesis { speak(utterance: unknown) { spoken.push(utterance); } }
      const page = openPage("", { speechSynthesis: new SpeechSynthesis() });
      const make = page.window as unknown as typeof globalThis;
      const utterance = new make.EventTarget();
      const errors: string[] = [];
      utterance.addEventListener("error", ({ type }) => errors.push(type));
      const speak = () => page.window.speechSynthesis.speak(utterance as SpeechSynthesisUtterance);
      speak();
      await soon(20);
      expect(spoken).toEqual([]);
      expect(errors).toEqual(["error"]);
      page.userPresses("pointerdown");
      speak();
      await soon(20);
      expect(spoken).toEqual([utterance]);
      expect(errors).toHaveLength(1);
    });

    it("stays quiet at a key that was not meant for it", () => {
      const page = openWithSound();
      page.scriptTakesIt();
      page.type("Enter");
      expect(page.window.tone).toMatchObject({ state: "suspended" });
    });
  });
});

describe("what a page may name itself", () => {
  it.each(["focus", "localStorage", "sessionStorage"])("%s", (name) => {
    const { window } = open("");
    // The rule a browser goes by when a script says "const focus": nothing fixed may have that name already.
    expect(Object.getOwnPropertyDescriptor(window, name)).toMatchObject({ configurable: true, writable: true });
  });

  it("keeps what only sounds like a peer connection", () => {
    const { window } = open(`<script>var left = Object.getOwnPropertyNames(window).filter((name) => window[name] && /RTC/.test(name)).join()</script>`, {}, { RTCDataChannel: 1, webkitRTCPeerConnection: 1, mozRTCIceCandidate: 1 });
    expect(window.left).toBe("");
    expect(typeof window.AbortController).toBe("function");
  });

  it("has no message object of the app, and may use its name", () => {
    const { window } = open(`<script>var had = "webkit" in window;</script><script>const webkit = 5; var own = webkit;</script>`, {}, { webkit: { messageHandlers: {} } });
    expect([window.had, window.own]).toEqual([false, 5]);
  });
});

describe("what a page may not have", () => {
  const LINK = `<link rel="preconnect" href="https://example.org">`;

  it.each([
    ["by name", `document.createElement("link")`],
    ["as the first element of a document", `document.implementation.createDocument("http://www.w3.org/1999/xhtml", "link", null).documentElement`],
    ["with a prefix", `document.implementation.createDocument("http://www.w3.org/1999/xhtml", "x:iframe", null).documentElement`],
    ["from the text of an element", `Object.assign(document.createElement("div"), { innerHTML: LINK }).firstChild`],
    ["from the text of a range", `document.createRange().createContextualFragment(LINK).firstChild`],
    ["from text put next to an element", `(document.body.insertAdjacentHTML("beforeend", LINK), document.body.lastChild)`],
    ["from the text of a page", `new DOMParser().parseFromString(LINK, "text/html").querySelector("link, x-link")`],
  ])("makes no link and no frame %s", (_, code) => {
    const { window, troubles } = open(`<script>Object.defineProperty(Document.prototype, "documentElement", { get: () => null });</script><script>var LINK = '${LINK}'; var made = ${code}</script>`);
    expect(troubles()).toEqual([]);
    expect((window.made as Element | null)?.localName ?? "none").toMatch(/^(div|x-link|none)$/);
  });

  const IN_XML = `Object.assign(document.implementation.createDocument("http://www.w3.org/1999/xhtml", "div", null).documentElement, { innerHTML: TEXT }).firstChild`;
  it.each([
    ["a plain prefix", `<a:link xmlns:a="http://www.w3.org/1999/xhtml"/>`],
    ["a prefix with other letters", `<é:link xmlns:é="http://www.w3.org/1999/xhtml"/>`],
    ["a prefix with an Ogham blank", `<a\u1680:link xmlns:a\u1680="http://www.w3.org/1999/xhtml"/>`],
    ["a prefix with a byte order mark", `<a\ufeff:link xmlns:a\ufeff="http://www.w3.org/1999/xhtml"/>`],
    ["a prefix that waits for the mark", `<a:link xmlns:a="http://www.w3.org/1999/xhtml" xmlns:x-a="http://www.w3.org/1999/xhtml"/>`],
    ["such a prefix with other letters", `<é:iframe xmlns:é="http://www.w3.org/1999/xhtml" xmlns:x-é="http://www.w3.org/1999/xhtml"/>`],
  ])("makes no link and no frame in XML with %s", (_, text) => {
    const { window, troubles } = open(`<script>var TEXT = ${inScript(text)}; var made = ${IN_XML}</script>`);
    expect(troubles()).toEqual([]);
    expect((window.made as Element).localName).toMatch(/^x-(link|iframe)$/);
  });

  it("has only the ways to HTML that are looked through", () => {
    const ways = `[Element.prototype.setHTML, ShadowRoot.prototype.setHTML, Document.parseHTML, Element.prototype.setHTMLUnsafe, Element.prototype.appendHTML, Element.prototype.insertAdjacentHTML]`;
    const { window } = open(`<script>var ways = ${ways}.map((way) => typeof way)</script>`, {}, {}, (page) => {
      const way = () => undefined;
      for (const owner of [page.Element.prototype, page.ShadowRoot.prototype]) Object.assign(owner, { setHTML: way, setHTMLUnsafe: way, appendHTML: way });
      Object.assign(page.Document, { parseHTML: way });
    });
    expect(window.ways).toEqual([...Array(5).fill("undefined"), "function"]);
  });

  it("never says what its scripts carry", async () => {
    const { window } = open(`<script>
const seen = window.seen = [];
new MutationObserver((all) => {
  for (const { oldValue, attributeName, addedNodes } of all) {
    if (attributeName === "nonce" || attributeName === "class") seen.push(oldValue);
    for (const node of addedNodes) if (node.localName === "script") seen.push(node.text, node.nonce);
  }
}).observe(document, { subtree: true, childList: true, attributes: true, attributeOldValue: true });
const old = document.createElement("i"); old.setAttribute("nonce", "n1"); old.className = "was"; document.body.append(old);
setTimeout(() => { old.setAttribute("nonce", ""); old.className = "is"; eval("1 + 1") });
document.addEventListener("securitypolicyviolation", (event) => seen.push(event.originalPolicy));
document.dispatchEvent(new SecurityPolicyViolationEvent("securitypolicyviolation"));
seen.push(typeof ReportingObserver);
</script>`);
    await soon(30);
    expect(window.seen).toEqual([undefined, "undefined", null, "was", expect.stringContaining("draggyMade("), undefined]);
    expect(JSON.stringify(window.seen)).not.toContain("n1");
  });
});

describe("a password field", () => {
  it("becomes a plain one that says so, also when a script makes it later", async () => {
    const { window } = open(`<input type="password">`, { passwordNote: "No passwords here" });
    window.document.body.append(Object.assign(window.document.createElement("input"), { type: "password" }));
    await soon();
    const fields = [...window.document.querySelectorAll("input")];
    fields[0].type = "password";
    await soon();
    expect(fields.map((field) => [field.type, field.placeholder])).toEqual(Array(2).fill(["text", "No passwords here"]));
  });
});
