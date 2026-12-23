// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeAll, describe, expect, it } from "vitest";

/** The script the browser agent runs before it presses Enter or Space (src-tauri/src/browser/act.rs). */
const script = readFileSync(join(__dirname, "../../src-tauri/src/browser/focus.js"), "utf8");
const focus = () => (0, eval)(script) as Record<string, string>;

const show = (html: string, focused?: string) => {
  document.body.innerHTML = html;
  if (focused) document.querySelector<HTMLElement>(focused)!.focus();
  return focus();
};

beforeAll(() => {
  // jsdom has no layout, so it leaves innerText out.
  Object.defineProperty(HTMLElement.prototype, "innerText", { configurable: true, get: function (this: HTMLElement) { return this.textContent; } });
});
afterEach(() => {
  document.body.innerHTML = "";
});

describe("what has the focus", () => {
  it.each([
    ["nothing", "<p>text</p>", undefined, { kind: "page" }],
    ["a text field", '<input id="x">', "#x", { kind: "field" }],
    ["a text area", '<textarea id="x"></textarea>', "#x", { kind: "field" }],
    ["a submit button", '<form><button id="x">Pay</button></form>', "#x", { kind: "control", role: "button", name: "Pay", inputType: "submit" }],
    ["a button outside a form", '<button id="x">More</button>', "#x", { kind: "control", role: "button", name: "More", inputType: "" }],
    ["a checkbox and its label", '<label>Agree <input type="checkbox" id="x"></label>', "#x", { kind: "toggle", role: "checkbox", name: "Agree" }],
    ["a link", '<a href="/x" id="x">Next</a>', "#x", { kind: "control", role: "link", name: "Next" }],
    ["a div that acts as a button", '<div role="button" tabindex="0" id="x">Delete</div>', "#x", { kind: "control", role: "button", name: "Delete" }],
    ["something unknown", '<div tabindex="0" id="x">?</div>', "#x", { kind: "unknown" }],
  ])("names %s", (_what, html, focused, expected) => {
    expect(show(html, focused)).toEqual({ origin: location.origin, ...expected });
  });

  it.each([
    ["a field", '<form><input id="x"><button type="button">Show</button><button>Pay now</button><button>Later</button></form>'],
    ["a checkbox", '<form><input type="checkbox" id="x"><input type="submit" value="Pay now"></form>'],
    ["a field tied to a form elsewhere", '<input id="x" form="f"><form id="f"><input type="image" alt="Pay now"></form>'],
  ])("says what Enter in %s would press", (_what, html) => {
    expect(show(html, "#x").submits).toBe("Pay now");
  });

  it("joins every label an icon button has", () => {
    const found = show('<span id="l">Remove</span><button id="x" aria-labelledby="l" title="Trash"><img alt="bin"></button>', "#x");
    expect(found.name).toBe("Remove Trash bin");
  });

  it("looks inside an open shadow root", () => {
    document.body.innerHTML = '<div id="host"></div>';
    const root = document.querySelector("#host")!.attachShadow({ mode: "open" });
    root.innerHTML = "<button>Send</button>";
    root.querySelector("button")!.focus();
    expect(focus()).toMatchObject({ kind: "control", name: "Send" });
  });
});
