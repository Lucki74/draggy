// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import MemoryEditor, { type MemoryTab } from "../project/MemoryEditor";

afterEach(cleanup);

const t = (key: string) => key;

function tab(id: string, extra: Partial<MemoryTab> = {}): MemoryTab {
  return { id, label: id, path: `${id}.md`, initial: `${id} text`, onSave: async () => null, ...extra };
}

describe("memory editor states", () => {
  it("shows a tab with no folder as unavailable with its reason", () => {
    const tabs = [tab("auto-project", { disabledReason: "Open a folder first.", initial: "" }), tab("instructions")];
    render(<MemoryEditor tabs={tabs} t={t} onClose={() => undefined} />);
    const projectTab = screen.getByRole("tab", { name: "auto-project" }) as HTMLButtonElement;
    expect(projectTab.getAttribute("aria-selected")).toBe("true");
    expect(projectTab.disabled).toBe(true);
    expect(screen.getByText("Open a folder first.")).toBeTruthy();
    expect((screen.getByRole("button", { name: "save" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("keeps unsaved text when switching tabs and back", () => {
    const tabs = [tab("first"), tab("second")];
    render(<MemoryEditor tabs={tabs} t={t} onClose={() => undefined} />);
    const box = screen.getByRole("textbox") as HTMLTextAreaElement;
    fireEvent.change(box, { target: { value: "unsaved edit" } });
    fireEvent.click(screen.getByRole("tab", { name: "second" }));
    expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toBe("second text");
    fireEvent.click(screen.getByRole("tab", { name: "first" }));
    expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toBe("unsaved edit");
  });

  it("disables save while a save is still running", async () => {
    let finish: (value: string | null) => void = () => undefined;
    const pending = new Promise<string | null>((resolve) => {
      finish = resolve;
    });
    const tabs = [tab("only", { onSave: () => pending })];
    render(<MemoryEditor tabs={tabs} t={t} onClose={() => undefined} />);
    const save = screen.getByRole("button", { name: "save" }) as HTMLButtonElement;
    fireEvent.click(save);
    expect(save.disabled).toBe(true);
    finish("Could not save.");
    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(save.disabled).toBe(false);
  });
});

describe("saving every tab", () => {
  it("writes the edits made in other tabs, not only the open one, then closes", async () => {
    const saved: string[] = [];
    const onClose = vi.fn();
    const record = (id: string) => async (text: string) => (saved.push(`${id}: ${text}`), null);
    const tabs = [tab("first", { onSave: record("first") }), tab("second", { onSave: record("second") }), tab("third", { onSave: record("third") })];
    render(<MemoryEditor tabs={tabs} t={t} onClose={onClose} />);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "first edit" } });
    fireEvent.click(screen.getByRole("tab", { name: "second" }));
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "second edit" } });
    fireEvent.click(screen.getByRole("button", { name: "save" }));
    await vi.waitFor(() => expect(onClose).toHaveBeenCalled());
    // The untouched third tab is left alone.
    expect(saved).toEqual(["first: first edit", "second: second edit"]);
  });

  it("writes a drafted tab nobody typed in, even when Save is pressed from another tab", async () => {
    const saved: string[] = [];
    const onClose = vi.fn();
    const record = (id: string) => async (text: string) => (saved.push(`${id}: ${text}`), null);
    const tabs = [tab("instructions", { unsaved: true, onSave: record("instructions") }), tab("auto-user", { onSave: record("auto-user") })];
    render(<MemoryEditor tabs={tabs} t={t} onClose={onClose} />);
    fireEvent.click(screen.getByRole("tab", { name: "auto-user" }));
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "a note" } });
    fireEvent.click(screen.getByRole("button", { name: "save" }));
    await vi.waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(saved).toEqual(["instructions: instructions text", "auto-user: a note"]);
  });

  it("always writes the open tab", async () => {
    const onSave = vi.fn(async () => null);
    render(<MemoryEditor tabs={[tab("instructions", { onSave })]} t={t} onClose={() => undefined} />);
    fireEvent.click(screen.getByRole("button", { name: "save" }));
    await vi.waitFor(() => expect(onSave).toHaveBeenCalledWith("instructions text"));
  });

  it("stops at a tab that fails, opens it with the error and stays open", async () => {
    const onClose = vi.fn();
    const later = vi.fn(async () => null);
    const tabs = [tab("first"), tab("second", { onSave: async () => "Disk full" }), tab("third", { onSave: later })];
    render(<MemoryEditor tabs={tabs} t={t} onClose={onClose} />);
    fireEvent.click(screen.getByRole("tab", { name: "second" }));
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "second edit" } });
    fireEvent.click(screen.getByRole("tab", { name: "third" }));
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "third edit" } });
    fireEvent.click(screen.getByRole("tab", { name: "first" }));
    fireEvent.click(screen.getByRole("button", { name: "save" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Disk full");
    expect(screen.getByRole("tab", { name: "second" }).getAttribute("aria-selected")).toBe("true");
    expect(later).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
  });
});

describe("the editor as a dialog", () => {
  it("shows a failed save in the theme's danger color", async () => {
    render(<MemoryEditor tabs={[tab("only", { onSave: async () => "Disk full" })]} t={t} onClose={() => undefined} />);
    fireEvent.click(screen.getByRole("button", { name: "save" }));
    const alert = await screen.findByRole("alert");
    expect(alert.className.split(" ")).toContain("text-danger");
    expect(alert.className).not.toContain("--text-danger");
  });

  it("is a modal dialog that puts the focus in the text", () => {
    render(<MemoryEditor tabs={[tab("only")]} t={t} onClose={() => undefined} />);
    expect(screen.getByRole("dialog").getAttribute("aria-modal")).toBe("true");
    expect(document.activeElement).toBe(screen.getByRole("textbox"));
  });

  it("closes on Escape", () => {
    const onClose = vi.fn();
    render(<MemoryEditor tabs={[tab("only")]} t={t} onClose={onClose} />);
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("does not close on Escape while a save is still running", async () => {
    let finish: (value: string | null) => void = () => undefined;
    const pending = new Promise<string | null>((resolve) => {
      finish = resolve;
    });
    const onClose = vi.fn();
    render(<MemoryEditor tabs={[tab("only", { onSave: () => pending })]} t={t} onClose={onClose} />);
    fireEvent.click(screen.getByRole("button", { name: "save" }));
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    expect(onClose).not.toHaveBeenCalled();
    finish(null);
    await vi.waitFor(() => expect(onClose).toHaveBeenCalledOnce());
  });
});

describe("closing with unsaved changes", () => {
  const scrim = () => document.querySelector('[aria-hidden="true"].fade-in') as HTMLElement;

  it("closes on a click beside it while nothing changed", () => {
    const onClose = vi.fn();
    render(<MemoryEditor tabs={[tab("first")]} t={t} onClose={onClose} />);
    fireEvent.click(scrim());
    expect(onClose).toHaveBeenCalled();
  });

  it.each([
    ["an edit", [tab("first")], true],
    ["a draft", [tab("first", { unsaved: true })], false],
  ])("ignores a click beside it while it holds %s, but Escape still closes it", (_what, tabs, edit) => {
    const onClose = vi.fn();
    render(<MemoryEditor tabs={tabs} t={t} onClose={onClose} />);
    if (edit) fireEvent.change(screen.getByRole("textbox"), { target: { value: "unsaved edit" } });
    fireEvent.click(scrim());
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.keyDown(document, { key: "Escape" });
    expect(onClose).toHaveBeenCalled();
  });
});
