// @vitest-environment jsdom
import { beforeAll, beforeEach, describe, expect, it } from "vitest";
import { FOCUS_TAKEN, keepFocus } from "../platform/keepFocus";

/** Where typing goes while pages run in frames. What a page may do inside its frame is in framePageStart.test.ts. */

let box: HTMLTextAreaElement;
let frame: HTMLIFrameElement;
let other: HTMLIFrameElement;
const settled = () => new Promise((resolve) => setTimeout(resolve, 5));
/** The page gets the focus. The app's window hears that it has lost it. */
const enter = (into: HTMLIFrameElement) => {
  into.tabIndex = -1;
  into.focus();
  window.dispatchEvent(new Event("blur"));
};
const say = (from: HTMLIFrameElement, type = FOCUS_TAKEN) => window.dispatchEvent(new MessageEvent("message", { data: { type }, source: from.contentWindow }));

beforeAll(keepFocus);
beforeEach(async () => {
  document.body.innerHTML = `<textarea></textarea><iframe></iframe><iframe></iframe>`;
  box = document.querySelector("textarea")!;
  [frame, other] = document.querySelectorAll("iframe");
  window.dispatchEvent(new Event("focus"));
  box.focus();
  await settled();
});

describe("typing while a page runs", () => {
  it("goes on in the message box, at the same place, after the page has taken the focus", async () => {
    box.value = "Dear Ada";
    box.setSelectionRange(2, 4);
    enter(frame);
    say(frame);
    await settled();
    expect(document.activeElement).toBe(box);
    expect([box.selectionStart, box.selectionEnd]).toEqual([2, 4]);
  });

  it("goes to the page when the user has moved in, whatever another page says", async () => {
    enter(frame);
    say(other);
    say(frame, "resize");
    await settled();
    expect(document.activeElement).toBe(frame);
  });

  it("goes nowhere when it went nowhere before", async () => {
    box.blur();
    await settled();
    enter(frame);
    say(frame);
    await settled();
    expect(document.activeElement).toBe(document.body);
    expect(document.body.hasAttribute("tabindex")).toBe(false);
  });

  it("goes nowhere when the field is gone", async () => {
    enter(frame);
    box.remove();
    say(frame);
    await settled();
    expect(document.activeElement).toBe(document.body);
  });
});

describe("another window in front", () => {
  it("lets no page take the focus meanwhile", async () => {
    window.dispatchEvent(new Event("blur"));
    enter(frame);
    await settled();
    expect(document.activeElement).toBe(box);
  });

  it("leaves the focus in the page that had it", async () => {
    enter(frame);
    window.dispatchEvent(new Event("focus"));
    await settled();
    expect(document.activeElement).toBe(frame);
  });
});
