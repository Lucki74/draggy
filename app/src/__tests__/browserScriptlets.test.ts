import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createContext, runInContext } from "node:vm";
import { describe, expect, it } from "vitest";

/** The page scripts behind the ad blocker's `##+js(...)` filters (src-tauri/src/browser/scriptlets.rs). */
const FUNCTIONS = {
  set: ["set-constant.js", "draggySetConstant"],
  aopr: ["abort-on-property-read.js", "draggyAbortOnPropertyRead"],
  nostif: ["no-setTimeout-if.js", "draggyNoSetTimeoutIf"],
  "json-prune": ["json-prune.js", "draggyJsonPrune"],
} as const;
const read = (file: string) => readFileSync(join(__dirname, "../../src-tauri/src/browser/scriptlets", file), "utf8");
const shared = read("shared.js");

type Filter = [keyof typeof FUNCTIONS, ...string[]];

/** A page that has these filters, called as the engine calls them. `run` is a script of the page itself. */
function page(filters: Filter[], before = "", readyState = "loading") {
  const timers: { source: string; ms: unknown }[] = [];
  const context = createContext({
    setTimeout: (callback: unknown, ms: unknown) => timers.push({ source: String(callback), ms }),
    document: { readyState },
    addEventListener: (event: string, listener: () => void) => listeners.push([event, listener]),
    Response: class {
      private readonly body: string;
      constructor(body: string) { this.body = body; }
      json() { return Promise.resolve(JSON.parse(this.body)); }
    },
  });
  const listeners: [string, () => void][] = [];
  const run = (script: string) => runInContext(script, context) as unknown;
  run("var window = globalThis;" + before);
  for (const [name, ...args] of filters) {
    const [file, call] = FUNCTIONS[name];
    // The lists the app loads have their arguments percent-encoded.
    const passed = args.map((arg) => JSON.stringify(encodeURIComponent(arg))).join(", ");
    run(`(() => { ${shared}\n${read(file)}\ntry { ${call}(${passed}); } catch (e) {} })()`);
  }
  return { run, timers, fire: (event: string) => listeners.filter(([name]) => name === event).forEach(([, listener]) => listener()) };
}

describe("set-constant", () => {
  it.each([
    ["undefined", "undefined"], ["null", "null"], ["true", "true"], ["false", "false"],
    ["0", "0"], ["-1", "-1"], ["240", "240"], ["", '""'], ["''", '""'], ['""', '""'],
    ["[]", "[]"], ["emptyArr", "[]"], ["{}", "{}"], ["emptyObj", "{}"],
  ])("reads the value %j as the lists mean it", (value, expected) => {
    expect(page([["set", "ads", value]]).run("ads === undefined ? 'undefined' : JSON.stringify(ads)")).toBe(expected);
  });

  it("knows the functions of the lists", () => {
    const { run } = page([["set", "a", "noopFunc"], ["set", "b", "trueFunc"], ["set", "c", "falseFunc"], ["set", "d", "throwFunc"]]);
    expect(run("[a(), b(), c()]")).toEqual([undefined, true, false]);
    expect(() => run("d()")).toThrow();
  });

  it.each([
    [["ads", "someFunc"]], [["ads", "32768"]], [["ads", "1.5"]], [["ads", "json:[1]"]], [["ads", "toString"]],
    [["ads", "{}", "as", "function"]], [["ads", "true", "later"]], [["", "true"]],
  ])("does nothing with %j, which it does not know", (args) => {
    expect(page([["set", ...args]]).run("var ads = 'page'; typeof ads + ads")).toBe("stringpage");
  });

  it("waits for the objects on the way, for several rules at once", () => {
    const { run } = page([["set", "app.ads.on", "false"], ["set", "app.ads.wall", "noopFunc"], ["set", "app.name", "''"]]);
    expect(run("typeof app")).toBe("undefined");
    expect(run("var app = { name: 'Site', other: 1 }; app.ads = { on: true, wall() { return 'wall'; } }; [app.ads.on, app.ads.wall(), app.name, app.other]")).toEqual([false, undefined, "", 1]);
  });

  it("holds against the page, but gives way to a value of another kind", () => {
    const { run } = page([["set", "a", "false"], ["set", "b", "false"]]);
    expect(run("a = true; b = { real: 1 }; [a, b.real]")).toEqual([false, 1]);
    expect(run("b = 5; b")).toBe(5);
    expect(page([["set", "text", "true"]], "var text = 'mine';").run("text")).toBe("mine");
  });

  it("replaces what the page declared before", () => {
    expect(page([["set", "ads", "false"]], "var ads = true;").run("ads")).toBe(false);
  });

  it("leaves objects of the browser alone until they are there", () => {
    const { run } = page([["set", "document.body.oncopy", "null"]], "Object.setPrototypeOf(document, { get body() { return this.real ?? null; } });");
    expect(run("document.body")).toBe(null);
    expect(run("document.real = { tag: 'BODY' }; document.body.tag")).toBe("BODY");
  });

  it("stays out of the page's loops when a rule names every object", () => {
    const { run } = page([["set", "Object.prototype.ads.on", "false"], ["set", "Object.prototype.wall", "false"]]);
    expect(run("var names = []; for (var name in { a: 1 }) names.push(name); names")).toEqual(["a"]);
    expect(run("var player = {}; player.ads = { on: true }; [player.ads.on, player.wall]")).toEqual([false, false]);
  });

  it("replaces a getter of the browser that cannot be read", () => {
    const { run } = page([["set", "Navigator.prototype.privacy", "false"]], "class Navigator { #on = true; get privacy() { return this.#on; } }; window.Navigator = Navigator;");
    expect(run("new Navigator().privacy")).toBe(false);
  });

  it("can wait for the page to load", () => {
    const { run, fire } = page([["set", "ads", "false", "3"]]);
    run("var ads = true;");
    fire("DOMContentLoaded");
    expect(run("ads")).toBe(true);
    fire("load");
    expect(run("ads")).toBe(false);
    expect(page([["set", "ads", "false", "3"]], "var ads = true;", "complete").run("ads")).toBe(false);
  });
});

describe("abort-on-property-read", () => {
  it("stops the script that reads the property, also in an object that comes later", () => {
    const { run } = page([["aopr", "popunder"], ["aopr", "loader.ads.serve"], ["aopr", "loader.track"]]);
    expect(() => run("popunder")).toThrow("popunder");
    expect(run("var loader = { ads: { serve() {}, fine: 1 }, track: 1 }; loader.ads.fine")).toBe(1);
    expect(() => run("loader.ads.serve()")).toThrow("loader.ads.serve");
    expect(() => run("loader.track")).toThrow("loader.track");
  });

  it("does nothing without a property or with more than one argument", () => {
    expect(page([["aopr", ""], ["aopr", "a", "b"]]).run("var a = 1; a")).toBe(1);
  });
});

describe("no-setTimeout-if", () => {
  /** Which of the page's timers still run their own code. */
  const kept = (filter: string[]) => {
    const { run, timers } = page([["nostif", ...filter]]);
    const ids = run("[setTimeout(() => adblock(), 500), setTimeout(function () { show() }, 3000), setTimeout('adBlock()'), setTimeout(() => show(), 7000)]");
    expect(ids).toEqual([1, 2, 3, 4]);
    return timers.flatMap(({ source }, at) => (/adblock|show/i.test(source) ? [at] : []));
  };

  it.each([
    [["adblock"], [1, 2, 3]],
    [["/adblock/i"], [1, 3]],
    [["/adblock|show\\(\\)/gi"], []],
    [["!show"], [1, 3]],
    [["!/adblock/i"], [0, 2]],
    [["show", "3000"], [0, 2, 3]],
    [["show", "!3000"], [0, 1, 2]],
    [["show", "2000-5000"], [0, 2, 3]],
    [["show", "4000-"], [0, 1, 2]],
    [["show", "-4000"], [0, 2, 3]],
    [["", "3000"], [0, 2, 3]],
    [["adBlock()", "0"], [0, 1, 3]],
    [["/^/"], []],
    [["/out.php"], [0, 1, 2, 3]],
  ])("with %j leaves the timers %j", (filter, expected) => {
    expect(kept(filter)).toEqual(expected);
  });

  it.each([[[]], [["", ""]], [["show", "soon"]], [["show", "!"]], [["show", "-"]], [["show", "1", "2"]], [["/(show/"]]])("does nothing with %j", (filter) => {
    expect(kept(filter)).toEqual([0, 1, 2, 3]);
  });
});

describe("json-prune", () => {
  const pruned = (filter: string[], value: unknown) => {
    const { run } = page([["json-prune", ...filter]]);
    return JSON.parse(run(`JSON.stringify(JSON.parse(${JSON.stringify(JSON.stringify(value))}))`) as string) as unknown;
  };

  it.each([
    [["ads"], { ads: 1, title: 2 }, { title: 2 }],
    [["ads video.ads"], { ads: 1, video: { ads: 1, id: 2 } }, { video: { id: 2 } }],
    [["list.[].ad"], { list: [{ ad: 1, id: 1 }, { id: 2 }] }, { list: [{ id: 1 }, { id: 2 }] }],
    [["list.[-].ad.id"], { list: [{ ad: { id: 0 } }, { id: 2 }, { ad: {} }] }, { list: [{ id: 2 }, { ad: {} }] }],
    [["pins.{-}.promo"], { pins: { a: { promo: 1 }, b: { id: 2 } } }, { pins: { b: { id: 2 } } }],
    [["pages.*.ad"], { pages: { a: { ad: 1, id: 1 }, b: { id: 2 } } }, { pages: { a: { id: 1 }, b: { id: 2 } } }],
    [["*", "*.adDomain"], { x: { adDomain: 1 }, y: 2 }, {}],
    [["ads", "wall.on"], { ads: 1, wall: { on: 0 } }, { wall: { on: 0 } }],
    [["ads", "wall.on"], { ads: 1, wall: {} }, { ads: 1, wall: {} }],
    [["ads.0.id"], { ads: [{ id: 1 }] }, { ads: [{}] }],
    [["ads", "", "stack"], { ads: 1 }, { ads: 1 }],
    [[], { ads: 1 }, { ads: 1 }],
    [["ads"], null, null],
  ])("with %j turns %j into %j", (filter, value, expected) => {
    expect(pruned(filter, value)).toEqual(expected);
  });

  it("prunes what a request answers too", async () => {
    const { run } = page([["json-prune", "ads"]], "var parse = JSON.parse;");
    expect(await run("new Response('{\"ads\":1,\"id\":2}').json().then((it) => JSON.stringify(it))")).toBe('{"id":2}');
  });
});
