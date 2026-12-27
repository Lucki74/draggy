import { createContext, runInContext } from "node:vm";
import { describe, expect, it } from "vitest";
import { guardScript } from "../chat/drawing/loopGuard";

/** Every loop and function of a page's script first asks whether the page has been busy for too long. Nothing else about
 * the script may change. */

type Step = () => void;
const run = (code: string, step: Step) => new Function("draggyStep", "draggyNote", code)(step, (error: unknown) => error) as unknown;
/** Code that gives something back, as the function it stands in. */
const asFunction = (code: string) => `return (${guardScript(`(function () {${code}\n})`, "expression")})()`;

/** The guarded script gives what the plain one gives. How often it asked comes with it. */
async function compare(code: string): Promise<{ result: unknown; asked: number }> {
  const guarded = asFunction(code);
  let asked = 0;
  const plain = await run(code, () => {});
  const result = await run(guarded, () => void (asked += 1));
  expect(result).toEqual(plain);
  expect(guarded.split("\n")).toHaveLength(code.split("\n").length + 1);
  return { result, asked };
}

describe("the question in each loop and function", () => {
  it.each([
    ["while", "let n = 0; while (n < 3) n++\nreturn n", 3, 3],
    ["do while", "let n = 0; do n++; while (n < 3)\nreturn n", 3, 3],
    ["do while without a semicolon", "let n = 0\ndo n++\nwhile (n < 3)\nreturn n", 3, 3],
    ["for with a block", "let n = 0; for (let i = 0; i < 3; i++) { n += i }\nreturn n", 3, 3],
    ["for with nothing in it", "let i; for (i = 0; i < 3; i++);\nreturn i", 3, 3],
    ["for in", "const k = []; for (const key in { a: 1, b: 2 }) k.push(key)\nreturn k.join('')", "ab", 2],
    ["for of in for of", "let n = 0; for (const a of [1, 2]) for (const b of [1, 2]) n += a * b\nreturn n", 9, 6],
    ["a loop around if and else", "let n = 0; for (const a of [1, 2, 3]) if (a % 2) n += a; else n -= a\nreturn n", 2, 3],
    ["labels, break and continue", "let n = 0; outer: for (const a of [1, 2, 3]) { inner: for (const b of [1, 2, 3]) { if (b === 2) continue outer; if (a === 3) break outer; n += 1 } }\nreturn n", 2, 8],
    ["a labelled loop as the body of another", "let n = 0; for (const a of [1, 2]) in_: for (const b of [1, 2]) { if (b > a) continue in_; n++ }\nreturn n", 3, 6],
    ["a closure for each turn", "const f = []; for (let i = 0; i < 3; i++) f.push(() => i)\nreturn f.map((g) => g())", [0, 1, 2], 9],
    ["an arrow function that gives an object", "const f = (a) => ({ a })\nreturn f(1)", { a: 1 }, 1],
    ["arrow functions in arrow functions", "const add = a => b => c => a + b + c\nreturn add(1)(2)(3)", 6, 3],
    ["an arrow function in a loop without a block", "let f; for (const a of [1]) f = () => a\nreturn f()", 1, 2],
    ["recursion", "const fib = (n) => n < 2 ? n : fib(n - 1) + fib(n - 2)\nreturn fib(6)", 8, 25],
    ["forEach, sort and replace", "let n = 0; [3, 1, 2].forEach(a => n += a)\nreturn [3, 1, 2].sort((a, b) => a - b).join('') + 'aa'.replace(/a/g, () => n)", "12366", 3 + 3 + 2],
    ["a generator", "function* g() { let i = 0; while (i < 3) yield i++ }\nreturn [...g()]", [0, 1, 2], 4],
    ["a template with a function in it", "return `a${[1, 2].map((n) => `<${n}>`).join('')}b while (x) y`", "a<1><2>b while (x) y", 2],
    ["loops in text, comments and patterns", "// while (true) {}\n/* for (;;) */ return 'for (;;) x'.replace(/do while/, '')", "for (;;) x", 0],
  ])("%s", async (_, code, result, asked) => {
    const compared = await compare(code);
    expect(compared.result).toEqual(result);
    expect(compared.asked).toBeGreaterThanOrEqual(asked);
  });

  it("keeps classes: fields, private names, getters, static blocks and a constructor before super()", async () => {
    const { result } = await compare(`class A { #n = 1; static all = []; static { for (const a of [1, 2]) this.all.push(a) } get n() { return this.#n } add = (k) => (this.#n += k) }
class B extends A { constructor() { super(); this.add(4) } }
return [new B().n, A.all]`);
    expect(result).toEqual([5, [1, 2]]);
  });

  it("keeps async functions, await in loops and for await", async () => {
    const { result } = await compare(`const wait = async (n) => await n
return (async () => { let n = 0; for (const p of [1, 2]) n += await wait(p); for await (const p of [wait(3)]) n += p; return n })()`);
    expect(result).toBe(6);
  });

  it.each([`"use strict"`, `"use strict";`, `'use strict' // yes\n`])("keeps a function strict: %s", async (rule) => {
    const { result } = await compare(`return (function () { ${rule}\nreturn this === undefined })()`);
    expect(result).toBe(true);
  });

  it("keeps the names and the number of arguments of functions", async () => {
    const { result } = await compare("const one = (a, b) => a; function two() {}\nreturn [one.name, one.length, two.name]");
    expect(result).toEqual(["one", 2, "two"]);
  });

  it("keeps the line of an error", () => {
    const guarded = guardScript("const f = () => {\n  for (;;) {\n    fail()\n  }\n}\nf()")!;
    expect(guarded.split("\n")[2]).toBe("    fail()");
  });

  it("keeps what a script declares for the scripts after it, with its names", () => {
    const page = createContext({ draggyStep: () => {}, draggyNote: (error: unknown) => error });
    const first = `"use strict"
var a = 1, list = [3]
let b = Math.max(2, 1), c
const { length } = [1, 2, 3], twice = (n) => n * 2, name = (function () {}), sum = [1, 2].reduce((x, y) => x + y) // a sum
class Shape { size = 4 }
function late() { return early() }
function early() { return b }
;[c] = list
label: for (const x of list) { if (x) break label }
if (a) { var d = late() }`;
    runInContext(guardScript(first)!, page);
    expect(runInContext("[a, b, c, d, length, twice(4), twice.name, name.name, sum, new Shape().size, typeof late].join()", page)).toBe("1,2,3,2,3,8,twice,name,3,4,function");
    expect(guardScript(first)!.split("\n")).toHaveLength(first.split("\n").length);
  });

  it.each([
    ["a variable next to it", "var g; function g() { return 1 } return g()"],
    ["a variable in a block", "if (true) { for (var [x, { g }] = [0, {}]; x; ); } function g() { return 1 } return typeof g === 'undefined' ? 1 : 2"],
    ["another function", "'use strict'; function g() { return 2 } function g() { return 1 } return g()"],
    ["a variable of a function in it", "function g() { return 1 } function h() { var g = 2; return g } return h() - g()"],
    ["an argument", "function a() { return 1 } return a()"],
  ])("keeps a function that has the name of %s", (_, body) => {
    const page = createContext({ draggyStep: () => {}, draggyNote: (error: unknown) => error });
    runInContext(guardScript(`function f(a) { ${body} }\nvar out = f(3)`)!, page);
    expect(runInContext("out", page)).toBe(1);
  });

  it.each([
    ["a line of its own", "missing.x()"],
    ["the value of a const", "const a = missing.x"],
    ["a variable", "var a = missing.x"],
    ["a function that is called later", "const later = () => { missing.x() }; function run() { later() }\nrun()"],
    ["a function with another one in it", "var later = function () { function inner() {} missing.x() }"],
    ["an arrow without a block", "var later = () => missing.x()"],
    ["a method", "class A { go() { return missing.x } }; new A().go()"],
  ])("writes down the error of %s, and lets it go on", (_, code) => {
    const noted: string[] = [];
    const page = createContext({ draggyStep: () => {}, draggyNote: (error: Error) => (noted.push(error.message), error) });
    // The browser calls a function that is called later, so nothing around the call can write it down.
    expect(() => {
      runInContext(guardScript(code)!, page);
      (page.later as () => void)();
    }).toThrow("missing is not defined");
    expect(new Set(noted)).toEqual(new Set(["missing is not defined"]));
  });

  it("reads modules, and code that has no strict rules", () => {
    expect(guardScript("export const a = 1; await 0; for (;;) break", "module")).toBe("export const a = 1; await 0; for (;;) {draggyStep();break}");
    expect(guardScript("with (Math) { var a = 010 }")).toContain("with (Math) { var a = 010 }");
  });

  it.each(["for (", "const a = 1; const a = 2", "return 1", "let x = ;"])("does not guess at what it cannot read: %s", (code) => {
    expect(guardScript(code)).toBeNull();
  });

  it("reads a long list and deep code without running out of room", () => {
    expect(guardScript(`const a = [${"1,".repeat(90_000)}]; for (;;) break`)).toContain("{draggyStep();break}");
    expect(guardScript(`const f = ${"a => ".repeat(500)}1`)?.match(/draggyStep/g)).toHaveLength(500);
  });

  it("ends every loop once the question is answered with an error", () => {
    let left = 50;
    const step = () => {
      left -= 1;
      if (left === 0) throw new Error("stop");
    };
    for (const code of ["while (true) {}", "for (;;);", "do ; while (true)", "const f = () => { try { f() } catch { f() } }; f()", "while (true) { try { while (true); } catch {} }"]) {
      left = 50;
      // The last one catches the first error, so the question has to go on being answered that way.
      expect(() => run(guardScript(code)!, () => (left <= 1 ? ((left = 1), step()) : step()))).toThrow("stop");
    }
  });
});
