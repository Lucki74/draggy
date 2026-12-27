// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";
import { translations } from "../translations";

const en = (key: string) => translations.en[key];
vi.mock("../Logo", () => ({ default: () => <i /> }));

const GB = 1024 ** 3;
const files = [
  { filename: "a.gguf", size: 5 * GB, capabilities: ["completion", "tools", "thinking"] },
  { filename: "b.gguf", size: 20 * GB, capabilities: ["completion", "vision"] },
];

beforeEach(() => {
  (window as unknown as { draggy: unknown }).draggy = {
    gguf: { listModels: vi.fn(async () => files), status: vi.fn(async () => ({ running: true, model: "/models/a.gguf" })) },
  };
});
afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

async function openMenu() {
  render(<ComposerPreview model="a.gguf" />);
  fireEvent.click(screen.getByRole("button", { name: "a" }));
  const dialog = await screen.findByRole("dialog", { name: en("model") });
  await within(dialog).findByText("b");
  const row = (name: string) => dialog.querySelector<HTMLElement>(`[data-model-choice="${name}"]`)!;
  return { dialog, row };
}

describe("the model menu", () => {
  it("says which model is loaded and how much another has to read, and tells about the row under the pointer", async () => {
    const { dialog, row } = await openMenu();
    await waitFor(() => expect(row("a.gguf").textContent).toContain("In memory"));
    expect(row("b.gguf").textContent).toMatch(/2\d(\.\d)? GB/);
    expect(row("b.gguf").textContent).not.toContain("In memory");

    expect(within(dialog).getByText("Can use: Tools, Thinking")).toBeTruthy();
    fireEvent.mouseEnter(row("b.gguf").closest("[data-model-row]")!);
    expect(within(dialog).getByText("Can use: Vision")).toBeTruthy();
  });

  it("keeps the ways to the settings", async () => {
    const { dialog } = await openMenu();
    expect(within(dialog).getAllByRole("button", { name: en("manageModels") })).toHaveLength(1);
    expect(within(dialog).getAllByRole("button", { name: en("providers") })).toHaveLength(1);
  });
});
