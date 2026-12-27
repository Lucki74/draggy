// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import ChatScreen from "../ChatScreen";
import { defaultSettings } from "../app/settings";
import { Dock } from "../ui/dock/Dock";
import { translations } from "../translations";
import { stayInApp } from "../platform/stayInApp";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

/** The page now gets every drop, so files reach the message box and the app's own drags stay what they are. */

const noop = () => {};
let stop: () => void;

beforeEach(() => {
  installFakeDraggyApi();
  stop = stayInApp();
});
afterEach(() => {
  stop();
  cleanup();
  clearFakeDraggyApi();
  localStorage.clear();
});

const notes = () => new File(["hello"], "notes.txt", { type: "text/plain" });
const filesDragged = (files: File[] = []) => ({ dataTransfer: { types: ["Files"], files, getData: () => "", dropEffect: "copy" } });

describe("a chat something is dragged over", () => {
  function mount() {
    render(
      <ChatScreen
        model="m"
        chat={{ id: "c", title: "", messages: [], updatedAt: 1, isGenerating: false }}
        surface="chat"
        settings={defaultSettings}
        onPatchSettings={noop}
        onSendMessage={noop}
        onRegenerate={noop}
        onSwitchVersion={noop}
        onEditMessage={noop}
        onStopGeneration={noop}
        onContinueGeneration={noop}
        onSelectModel={noop}
        onOpenSettings={noop}
        onNewChat={noop}
      />,
    );
    return document.querySelector("form textarea") as HTMLTextAreaElement;
  }

  it("offers to take a file and attaches it on the message box", async () => {
    const box = mount();
    fireEvent.dragOver(box, filesDragged());
    expect(screen.getByText(translations.en.dropFiles)).toBeTruthy();
    await act(async () => void fireEvent.drop(box, filesDragged([notes()])));
    expect(await screen.findByText(/notes\.txt/)).toBeTruthy();
  });

  it("offers nothing for a queued message or a pane's tab on its way through, and lets text into the box", () => {
    const box = mount();
    const text = { dataTransfer: { types: ["text/plain"], files: [] } };
    expect(fireEvent.dragOver(box, text)).toBe(true);
    expect(screen.queryByText(translations.en.dropFiles)).toBeNull();
    expect(fireEvent.drop(box, text)).toBe(true);
  });
});

describe("the side panes' tabs", () => {
  const mount = () => {
    const onMovePane = vi.fn();
    render(
      <Dock
        layout={{ panes: ["plan", "file"], active: "file", width: 450, file: "main.ts", split: null }}
        width={450}
        t={(key) => translations.en[key] || key}
        paneTitles={{ plan: "Plan", file: "main.ts" }}
        renderPane={() => null}
        onSelectPane={noop}
        onClosePane={noop}
        onMovePane={onMovePane}
      />,
    );
    return onMovePane;
  };
  const tab = () => screen.getByRole("tab", { name: /main\.ts/ });

  it("still change places", () => {
    const moved = mount();
    fireEvent.drop(tab(), { dataTransfer: { types: ["text/plain"], getData: () => "0" } });
    expect(moved).toHaveBeenCalledWith(0, 1);
  });

  it("stay where they are when a file is dropped on one", () => {
    const moved = mount();
    expect(fireEvent.drop(tab(), filesDragged([notes()]))).toBe(false);
    expect(moved).not.toHaveBeenCalled();
  });
});
