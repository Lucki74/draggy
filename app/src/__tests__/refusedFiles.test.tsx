// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { useChatSession } from "../chat/useChatSession";
import type { AppSettings, ChatSession } from "../types";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";

/** The line about a file that was not taken stays, or the message goes out and its writer believes the file was in it. */

const nothing = () => {};
const LONG_MS = 60_000;
let nextId = 0;

const chatWithOneMessage = () =>
  ({ id: `refused-${++nextId}`, title: "", messages: [{ id: "m", role: "user", content: "Hi" }], updatedAt: 0 }) as unknown as ChatSession;

function open(first = chatWithOneMessage()) {
  const view = renderHook(
    ({ chat }) =>
      useChatSession({ model: "", chat, surface: "chat", settings: {} as AppSettings, skills: [], onNewChat: nothing, onOpenSettings: nothing, onPatchSettings: nothing, t: (key) => key }),
    { initialProps: { chat: first } },
  );
  const session = () => view.result.current;
  return {
    session,
    show: (chat: ChatSession) => view.rerender({ chat }),
    lines: () => [...session().refusedFiles, ...session().fileErrors],
    add: (...names: string[]) => act(() => session().processFiles(names.map((name) => new File([name.endsWith(".exe") ? new Uint8Array(64) : "a,b"], name)))),
    wait: () => act(() => vi.advanceTimersByTimeAsync(LONG_MS)),
  };
}

beforeEach(() => {
  localStorage.clear();
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const readDocument = vi.fn(async (name: string) =>
    name === "scan.pdf" ? { success: false, error: "no text in it" } : { success: true, text: "the start", truncated: true },
  );
  (window as { draggy?: unknown }).draggy = { readDocument };
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  delete (window as { draggy?: unknown }).draggy;
});

describe("the line about a refused file", () => {
  it("stays until the message is sent", async () => {
    const { add, wait, lines, session } = open();
    await add("scan.pdf");
    await wait();
    expect(lines()).toEqual(["scan.pdf - no text in it"]);
    act(() => session().clearAttachments());
    expect(lines()).toEqual([]);
  });

  it("goes when a file that works is added after it, not when another one is refused", async () => {
    const { add, lines } = open();
    await add("scan.pdf");
    await add("setup.exe");
    await add("scan.pdf");
    expect(lines()).toEqual(["scan.pdf - no text in it", "setup.exe - unsupportedFile"]);
    await add("scan.csv");
    expect(lines()).toEqual([]);
  });

  it("stays beside the files that were taken with it", async () => {
    const { add, wait, lines, session } = open();
    await add("scan.pdf", "sales.csv");
    await wait();
    expect(lines()).toEqual(["scan.pdf - no text in it"]);
    expect(session().attachedFiles.map((file) => file.name)).toEqual(["sales.csv"]);
  });

  it("belongs to its chat, as the attached files do", async () => {
    const [first, second] = [chatWithOneMessage(), chatWithOneMessage()];
    const { add, lines, show } = open(first);
    await add("scan.pdf");
    show(second);
    expect(lines()).toEqual([]);
    show(first);
    expect(lines()).toEqual(["scan.pdf - no text in it"]);
  });

  it("closes alone", async () => {
    const { add, lines, session } = open();
    await add("scan.pdf", "setup.exe");
    act(() => session().dismissRefused("scan.pdf - no text in it"));
    expect(lines()).toEqual(["setup.exe - unsupportedFile"]);
  });

  it("has a button for that, which leaves the cursor in the message box", () => {
    const dismissRefused = vi.fn();
    render(<ComposerPreview refusedFiles={["scan.pdf - no text in it"]} dismissRefused={dismissRefused} />);
    expect(screen.getByRole("alert").textContent).toBe("scan.pdf - no text in it");
    fireEvent.click(screen.getByRole("button", { name: "Dismiss: scan.pdf - no text in it" }));
    expect(dismissRefused).toHaveBeenCalledWith("scan.pdf - no text in it");
    expect(document.activeElement).toBe(screen.getByRole("textbox"));
  });
});

it("a note about a file that was taken still goes by itself", async () => {
  const { add, wait, lines } = open();
  await add("report.pdf");
  expect(lines()).toEqual(["report.pdf - documentCut"]);
  await wait();
  expect(lines()).toEqual([]);
});
