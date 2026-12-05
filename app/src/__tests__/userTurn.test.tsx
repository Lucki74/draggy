// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { UserTurn } from "../chat/UserTurn";
import MessageItem from "../chat/MessageItem";
import { defaultSettings } from "../app/settings";
import { translations } from "../translations";

afterEach(cleanup);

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
