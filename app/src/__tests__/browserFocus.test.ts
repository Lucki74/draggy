// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeAll, describe, expect, it } from "vitest";

/** The script the browser agent runs before it presses Enter or Space (src-tauri/src/browser/act.rs). */
const script = readFileSync(join(__dirname, "../../src-tauri/src/browser/focus.js"), "utf8");
const look = (0, eval)(script) as (point: { x: number; y: number } | null) => Record<string, string>;
const focus = () => look(null);

const show = (html: string, focused?: string) => {
  document.body.innerHTML = html;
  if (focused) document.querySelector<HTMLElement>(focused)!.focus();
  return focus();
};

beforeAll(() => {
  customElements.define(
    "closed-button",
    class extends HTMLElement {
      constructor() {
        super();
        this.attachShadow({ mode: "closed" }).innerHTML = "<button>Delete</button>";
      }
    },
  );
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

  it.each([
    ["a search field", '<form><input type="search" id="x"><button>Go</button></form>'],
    ["a field with the role", '<form method="GET"><input role="searchbox" id="x"></form>'],
    ["a field of a search form", '<form role="search"><textarea id="x"></textarea><input type="hidden" name="lang"><select></select></form>'],
    ["a form in a search landmark", '<div role="search"><form><input id="x"></form></div>'],
    ["the button of a search", '<form role="search"><input><button id="x">Go</button></form>'],
    ["the address it opens", '<form action="/search?form=QB"><textarea id="x" name="q"></textarea><button>Search</button></form>'],
    ["a whole address with a slash at the end", '<form action="https://example.com/en/search/"><input id="x" name="q"></form>'],
    ["the button of a form with such an address", '<form action="search"><input name="q"><button id="x">Search</button></form>'],
    ["the address its button opens", '<form action="/ask"><input id="x" name="q"><button formaction="/search">Search</button></form>'],
    ["its one field that is drawn or named", '<form action="/search"><input type="submit" name="search" value="Search"><textarea id="x" name="q"></textarea><div style="display: none"><input type="file"><input type="text"></div></form>'],
  ])("knows a plain search by %s", (_what, html) => {
    expect(show(html, "#x")).toMatchObject({ search: true });
  });

  it.each([
    ["does not say so", '<form><input id="x" name="q"><button>Search</button></form>'],
    ["opens a chat", '<form action="/chat"><textarea id="x" name="message"></textarea><button>Send</button></form>'],
    ["has search only inside its address", '<form action="/search/save"><input id="x" name="q"></form>'],
    ["ends in a longer word", '<form action="/research"><input id="x" name="q"></form>'],
    ["has search only behind the path", '<form action="/chat?from=/search"><input id="x" name="q"></form>'],
    ["has an address nobody can open", '<form action="https://[/search"><input id="x" name="q"></form>'],
    ["runs a script", '<form action="javascript:/search"><input id="x" name="q"></form>'],
    ["opens another address with its button", '<form action="/search"><input id="x" name="q"><button formaction="/ask">Go</button></form>'],
    ["has a second field that is only hidden", '<form action="/search"><input id="x" name="q"><input name="note" style="display: none"></form>'],
    ["has a second field that only has no name", '<form action="/search"><input id="x" name="q"><input></form>'],
    ["posts, with a hidden field without a name", '<form action="/search" method="post"><input id="x" name="q"><input style="display: none"></form>'],
    ["does not say so, with a hidden field without a name", '<form action="/chat"><input id="x" name="q"><input style="display: none"></form>'],
    ["posts to such an address", '<form action="/search" method="post"><input id="x" name="q"></form>'],
    ["has a second field and such an address", '<form action="/search"><input id="x" name="q"><input name="note"></form>'],
    ["posts", '<form role="search" method="post"><input id="x"></form>'],
    ["posts through its button", '<form role="search"><input id="x"><button formmethod="post">Go</button></form>'],
    ["has a second field", '<form role="search"><input id="x"><textarea></textarea></form>'],
    ["has a password", '<form><input type="search" id="x"><input type="password"></form>'],
    ["is no form", '<input type="search" id="x">'],
    ["is sent by another button", '<form role="search"><input><button>Go</button><button id="x">Save</button></form>'],
  ])("takes no form for a search that %s", (_what, html) => {
    expect(show(html, "#x")).not.toHaveProperty("search");
  });

  it.each(["", ' action=""', ' action="#"', ' action="?ask=1"'])("does not go by the address of the page for a form with%s", (action) => {
    history.pushState(null, "", "/search");
    try {
      expect(show(`<form${action}><input id="x" name="message"></form>`, "#x")).not.toHaveProperty("search");
    } finally {
      history.pushState(null, "", "/");
    }
  });

  it("says what a click at a point would press", () => {
    document.body.innerHTML = '<button><span>Delete</span></button>';
    document.elementFromPoint = () => document.querySelector("span");
    expect(look({ x: 4, y: 4 })).toMatchObject({ kind: "control", role: "button", name: "Delete" });
  });

  it.each([
    ["an icon with a role of its own", '<button aria-label="Delete account"><svg role="img" id="x"></svg></button>', { kind: "control", role: "button", name: "Delete account" }],
    ["text with a role of its own", '<button><span role="presentation" id="x">Delete all</span></button>', { kind: "control", name: "Delete all" }],
    ["a div with the hand pointer", '<div style="cursor: pointer"><b id="x">Delete</b> everything</div>', { kind: "control", role: "area", name: "Delete everything" }],
    ["a div with a click handler", '<div onclick="void 0" id="x">Delete</div>', { kind: "control", role: "area", name: "Delete" }],
    ["the label of a checkbox", '<label>Delete my data <b id="x">now</b><input type="checkbox"></label>', { kind: "toggle", role: "checkbox", name: "Delete my data now" }],
    ["an icon font without a name", '<button class="btn"><i class="fa fa-trash" id="x">\uF1F8</i></button>', { kind: "control", role: "button", name: "", hint: "btn x fa fa trash" }],
    ["an icon the page names in one word", '<button data-testid="deleteRow"><svg id="x"></svg></button>', { kind: "control", name: "", hint: "delete Row x" }],
    ["a card that holds a button of its own", '<div onclick="void 0"><p id="x">Trip to Rome</p><button>Delete</button></div>', { kind: "control", role: "area", name: "Trip to Rome" }],
    ["a card with much text", `<div onclick="void 0"><p id="x">${"Order now and more ".repeat(9)}</p></div>`, { kind: "unknown" }],
    ["a button that is off", '<button disabled><b id="x">Delete</b></button>', { kind: "unknown" }],
    ["another page inside an object", '<object id="x"></object>', { kind: "frame" }],
    ["a component that hides its inside", '<closed-button id="x" class="deleteAll"></closed-button>', { kind: "control", role: "area", name: "", hint: "" }],
    ["a plus sign", '<button id="x">+</button>', { kind: "control", role: "button", name: "+" }],
    ["a link with a longer title", '<a href="/x" id="x" title="Delete this message from your inbox">Delete</a>', { kind: "control", role: "link", name: "Delete" }],
    ["plain text", '<p id="x">Delete</p>', { kind: "unknown" }],
  ])("finds what a click on %s presses", (_what, html, expected) => {
    document.body.innerHTML = html;
    document.elementFromPoint = () => document.querySelector("#x");
    expect(look({ x: 4, y: 4 })).toMatchObject(expected);
  });

  it("says when a click lands in a frame it cannot read", () => {
    document.body.innerHTML = "<iframe></iframe>";
    const frame = document.querySelector("iframe")!;
    document.elementFromPoint = () => frame;
    Object.defineProperty(frame, "contentDocument", { value: null });
    expect(look({ x: 4, y: 4 }).kind).toBe("frame");
  });

  it("finds the button in a component around its slotted text", () => {
    document.body.innerHTML = '<div id="host"><i id="x">Delete</i></div>';
    const root = document.querySelector("#host")!.attachShadow({ mode: "open" });
    root.innerHTML = '<button aria-label="Delete it"><slot></slot></button>';
    root.elementFromPoint = () => document.querySelector("#x");
    document.elementFromPoint = () => document.querySelector("#x");
    expect(look({ x: 4, y: 4 })).toMatchObject({ kind: "control", role: "button" });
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
