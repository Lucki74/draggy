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
        onSwitchVersion={vi.fn()}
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
});
