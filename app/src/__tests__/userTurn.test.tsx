// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { forgetOpenEdits } from "../chat/openEdits";
import { UserTurn } from "../chat/UserTurn";
import MessageItem from "../chat/MessageItem";
import { defaultSettings } from "../app/settings";
import { translations } from "../translations";
import type { Attachment } from "../types";

afterEach(() => {
  cleanup();
  forgetOpenEdits("");
});

describe("UserTurn", () => {
  it("shows markdown in a user message as raw text", () => {
    const content = "# Title\n\n**bold** `code` [link](https://example.com)\n- item\n\\(x\\)";
    const { container } = render(
      <UserTurn
        msg={{ id: "u1", role: "user", content }}
        idx={0}
        text={content}
        onEditMessage={vi.fn()}
        onSwitchVersion={vi.fn()} copiedIndex={null} copyToClipboard={vi.fn()}
        totalVersions={1}
        currentVersionIndex={0}
        t={(key) => key}
      />,
    );
    expect(container.querySelector(".whitespace-pre-wrap")?.textContent).toBe(content);
    expect(container.querySelector("h1, strong, code, a, li")).toBeNull();
  });

  // jsdom does no layout. In Chromium the edit box of "hi" measured 44 px wide until every box up
  // to the row had a definite width; then min(320px, 100%) resolved and it measured 320 px.
  it("gives the edit box a definite width to resolve its minimum against", () => {
    const { container } = render(
      <MessageItem
        msg={{ id: "u1", role: "user", content: "hi" }}
        idx={0}
        isGenerating={false}
        isLast={false}
        onRegenerate={() => {}}
        onSwitchVersion={() => {}}
        copiedIndex={null}
        copyToClipboard={() => {}}
        settings={{ ...defaultSettings, showMetrics: false }}
        onEditMessage={() => {}}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: translations.en.edit }));
    const row = container.querySelector(".message-container");
    let box = screen.getByRole("textbox").parentElement;
    expect(box?.className).toContain("min-w-[min(320px,100%)]");
    while (box?.parentElement && box.parentElement !== row) {
      box = box.parentElement;
      expect(box.classList.contains("w-full"), box.className).toBe(true);
    }
    expect(box?.parentElement).toBe(row);
    expect(row?.classList.contains("w-full")).toBe(true);
  });
  it("sends nothing when the edit is cancelled", () => {
    const onEditMessage = vi.fn();
    render(<UserTurn msg={{ id: "u1", role: "user", content: "hi" }} idx={0} text="hi" onEditMessage={onEditMessage} onSwitchVersion={vi.fn()} copiedIndex={null} copyToClipboard={vi.fn()} totalVersions={1} currentVersionIndex={0} t={(key) => key} />);
    fireEvent.click(screen.getByRole("button", { name: "edit" }));
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "changed" } });
    fireEvent.click(screen.getByRole("button", { name: "cancel" }));
    expect(onEditMessage).not.toHaveBeenCalled();
    expect(screen.getByText("hi")).toBeTruthy();
  });

  describe("the version arrows", () => {
    const turn = (totalVersions: number) =>
      render(<UserTurn msg={{ id: "u1", role: "user", content: "hi" }} idx={0} text="hi" onEditMessage={vi.fn()} onSwitchVersion={vi.fn()} onRewind={vi.fn()} copiedIndex={null} copyToClipboard={vi.fn()} totalVersions={totalVersions} currentVersionIndex={totalVersions - 1} t={(key) => translations.en[key]} />);
    /** What shows only under the pointer or with the focus. */
    const waits = (node: HTMLElement) => node.closest(".opacity-0") !== null;

    it("stay in sight at the end of the row, while the other buttons wait for the pointer", () => {
      turn(2);
      expect(waits(screen.getByText("2 / 2"))).toBe(false);
      expect(["Copy", "Edit", "Rewind to here"].map((name) => waits(screen.getByRole("button", { name })))).toEqual([true, true, true]);
      expect(screen.getAllByRole("button").at(-1)?.getAttribute("aria-label")).toBe("Next version");
    });

    it("say that the earlier versions are kept, in the tooltip and to a screen reader", () => {
      turn(2);
      const kept = "Earlier versions and their answers are kept";
      expect(screen.getByText("2 / 2").title).toBe(kept);
      for (const name of ["Previous version", "Next version"]) expect(screen.getByRole("button", { name, description: kept })).toBeTruthy();
    });

    it("are not there for a question that was never edited", () => {
      turn(1);
      expect(screen.queryByRole("button", { name: "Previous version" })).toBeNull();
      expect(screen.queryByText("Earlier versions and their answers are kept")).toBeNull();
    });
  });

  describe("editing with the keyboard", () => {
    const edit = (onEditMessage: () => void, attachments?: Attachment[]) => {
      render(<UserTurn msg={{ id: "u1", role: "user", content: "hi", attachments }} idx={3} text="hi" onEditMessage={onEditMessage} onSwitchVersion={vi.fn()} copiedIndex={null} copyToClipboard={vi.fn()} totalVersions={1} currentVersionIndex={0} t={(key) => translations.en[key]} />);
      fireEvent.click(screen.getByRole("button", { name: "Edit" }));
      const box = screen.getByRole("textbox");
      fireEvent.change(box, { target: { value: "changed" } });
      return box;
    };

    it("says Send on the button and sends with it", () => {
      const onEditMessage = vi.fn();
      edit(onEditMessage);
      expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Send" }));
      expect(onEditMessage).toHaveBeenCalledExactlyOnceWith(3, "changed");
    });

    it("sends once with Enter, also while the key is held down", () => {
      const onEditMessage = vi.fn();
      const box = edit(onEditMessage);
      expect(fireEvent.keyDown(box, { key: "Enter" })).toBe(false);
      expect(fireEvent.keyDown(box, { key: "Enter", repeat: true })).toBe(false);
      expect(onEditMessage).toHaveBeenCalledExactlyOnceWith(3, "changed");
    });

    it("leaves Shift+Enter and an IME's Enter to the text", () => {
      const onEditMessage = vi.fn();
      const box = edit(onEditMessage);
      expect(fireEvent.keyDown(box, { key: "Enter", shiftKey: true })).toBe(true);
      expect(fireEvent.keyDown(box, { key: "Enter", isComposing: true })).toBe(true);
      expect(onEditMessage).not.toHaveBeenCalled();
    });

    it("sends with Enter where no mouse is found, as the message box does", () => {
      const noMouse = vi.spyOn(window, "matchMedia").mockImplementation((query) => ({ matches: query === "(hover: none)" }) as MediaQueryList);
      const onEditMessage = vi.fn();
      expect(fireEvent.keyDown(edit(onEditMessage), { key: "Enter" })).toBe(false);
      noMouse.mockRestore();
      expect(onEditMessage).toHaveBeenCalledExactlyOnceWith(3, "changed");
    });

    it("sends with Ctrl+Shift+Enter, as the message box does", () => {
      const onEditMessage = vi.fn();
      fireEvent.keyDown(edit(onEditMessage), { key: "Enter", ctrlKey: true, shiftKey: true });
      expect(onEditMessage).toHaveBeenCalledExactlyOnceWith(3, "changed");
    });

    it("cancels with Escape, keeps the key from stopping a reply, and goes back to the Edit button", () => {
      const onEditMessage = vi.fn();
      const behind = vi.fn();
      document.addEventListener("keydown", behind);
      fireEvent.keyDown(edit(onEditMessage), { key: "Escape" });
      document.removeEventListener("keydown", behind);
      expect(screen.queryByRole("textbox")).toBeNull();
      expect(document.activeElement).toBe(screen.getByRole("button", { name: "Edit" }));
      expect(behind).not.toHaveBeenCalled();
      expect(onEditMessage).not.toHaveBeenCalled();
    });

    it("sends no empty message, but does send files without text", () => {
      const onEditMessage = vi.fn();
      const box = edit(onEditMessage);
      fireEvent.change(box, { target: { value: "  " } });
      fireEvent.keyDown(box, { key: "Enter" });
      expect((screen.getByRole("button", { name: "Send" }) as HTMLButtonElement).disabled).toBe(true);
      expect(onEditMessage).not.toHaveBeenCalled();
      fireEvent.keyDown(box, { key: "Escape" });
      cleanup();
      const withFile = edit(onEditMessage, [{ name: "a.txt", type: "text/plain", content: "a" }]);
      fireEvent.change(withFile, { target: { value: "" } });
      fireEvent.keyDown(withFile, { key: "Enter" });
      expect(onEditMessage).toHaveBeenCalledOnce();
    });
  });

  it("copies the text as typed and offers no copy for attachments alone", () => {
    const copyToClipboard = vi.fn();
    const { rerender } = render(<UserTurn msg={{ id: "u1", role: "user", content: "expanded prompt", typedText: "/fix it" }} idx={2} text="expanded prompt" onEditMessage={vi.fn()} onSwitchVersion={vi.fn()} copiedIndex={null} copyToClipboard={copyToClipboard} totalVersions={1} currentVersionIndex={0} t={(key) => key} />);
    fireEvent.click(screen.getByRole("button", { name: "copy" }));
    expect(copyToClipboard).toHaveBeenCalledWith("/fix it", 2);
    rerender(<UserTurn msg={{ id: "u1", role: "user", content: "", attachments: [{ name: "a.png", type: "image/png", content: "data:image/png;base64," }] }} idx={2} text="" onEditMessage={vi.fn()} onSwitchVersion={vi.fn()} copiedIndex={null} copyToClipboard={copyToClipboard} totalVersions={1} currentVersionIndex={0} t={(key) => key} />);
    expect(screen.queryByRole("button", { name: "copy" })).toBeNull();
  });

  // Saving an edit rewinds, and a rewind waits for the running reply, so editing does too.
  it("turns editing off while a reply is being written, like rewind", () => {
    render(<UserTurn msg={{ id: "u1", role: "user", content: "hi" }} idx={0} text="hi" onEditMessage={vi.fn()} onSwitchVersion={vi.fn()} copiedIndex={null} copyToClipboard={vi.fn()} onRewind={vi.fn()} forkDisabled totalVersions={1} currentVersionIndex={0} t={(key) => key} />);
    expect((screen.getByRole("button", { name: "editBusy" }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: "rewindBusy" }) as HTMLButtonElement).disabled).toBe(true);
  });
});
