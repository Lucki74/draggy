// @vitest-environment jsdom
import { afterAll, beforeAll, beforeEach, expect, it } from "vitest";
import { dropRemovedCursor } from "../platform/removedField";

/** WebKitGTK leaves a cursor where a removed field was, and crashes on it. jsdom does not, so the tests put one there. */

const settled = () => new Promise((resolve) => setTimeout(resolve));
const hasCursor = () => document.getSelection()!.rangeCount > 0;
const [row, field, button, other] = ["div", "input", "button", "textarea"].map((tag) => () => document.querySelector<HTMLElement>(tag)!);

beforeAll(() => {
  Object.defineProperty(navigator, "userAgent", { value: "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15", configurable: true });
  dropRemovedCursor();
});
afterAll(() => void delete (navigator as { userAgent?: string }).userAgent);

beforeEach(() => {
  document.body.innerHTML = `<section><div><input></div></section><button></button><textarea></textarea><p>word</p>`;
  field().focus();
  document.getSelection()!.collapse(document.querySelector("section")!, 0);
});

it.each([
  ["nothing takes the focus", () => field().remove()],
  ["it goes with what is around it", () => row().remove()],
  ["the focus moves on as it goes", () => (field().remove(), button().focus())],
  ["the focus moved on before", () => (button().focus(), field().remove())],
])("lets go of the cursor of a text field that leaves the page when %s", async (_when, change) => {
  change();
  await settled();
  expect(hasCursor()).toBe(false);
});

it.each([
  ["something else leaves the page", () => button().remove()],
  ["another text field has it", () => (field().remove(), other().focus())],
  ["the user has selected text since", () => (document.getSelection()!.selectAllChildren(document.querySelector("p")!), field().remove())],
])("leaves it alone when %s", async (_when, change) => {
  change();
  await settled();
  expect(hasCursor()).toBe(true);
});
