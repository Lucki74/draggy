// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { useState } from "react";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { ComposerQueueContext, type ComposerQueue } from "../chat/composerQueue";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";

afterEach(cleanup);

function queueFixture(): ComposerQueue {
  return {
    chatId: "preview",
    running: true,
    queue: [
      { id: "a", content: "first note" },
      { id: "b", content: "second note" },
    ],
    enqueue: vi.fn(),
    steer: vi.fn(),
    sendNow: vi.fn(),
    editQueued: vi.fn(),
    removeQueued: vi.fn(),
    moveQueued: vi.fn(),
    sendQueuedNow: vi.fn(),
  };
}

function field(): HTMLTextAreaElement {
  const node = document.querySelector<HTMLTextAreaElement>("form textarea");
  if (!node) throw new Error("composer field missing");
  return node;
}

describe("Composer while a reply generates", () => {
  it("Enter hands the text to the running turn instead of stopping", () => {
    const queue = queueFixture();
    const onSendMessage = vi.fn();
    render(
      <ComposerQueueContext.Provider value={queue}>
        <ComposerPreview generating attachedFiles={[]} onSendMessage={onSendMessage} />
      </ComposerQueueContext.Provider>,
    );

    fireEvent.change(field(), { target: { value: "next thing" } });
    fireEvent.keyDown(field(), { key: "Enter" });

    expect(queue.steer).toHaveBeenCalledWith("next thing");
    expect(queue.enqueue).not.toHaveBeenCalled();
    expect(onSendMessage).not.toHaveBeenCalled();
    expect(field().value).toBe("");
  });

  it("Ctrl+Enter queues the text for after the turn", () => {
    const queue = queueFixture();
    render(
      <ComposerQueueContext.Provider value={queue}>
        <ComposerPreview generating attachedFiles={[]} />
      </ComposerQueueContext.Provider>,
    );

    fireEvent.change(field(), { target: { value: "later thing" } });
    fireEvent.keyDown(field(), { key: "Enter", ctrlKey: true });

    expect(queue.enqueue).toHaveBeenCalledWith("later thing", [], undefined);
    expect(queue.steer).not.toHaveBeenCalled();
  });

  it("Enter with attached files falls back to the queue, since a steer note carries none", () => {
    const queue = queueFixture();
    render(
      <ComposerQueueContext.Provider value={queue}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );

    fireEvent.change(field(), { target: { value: "look at this" } });
    fireEvent.keyDown(field(), { key: "Enter" });

    expect(queue.steer).not.toHaveBeenCalled();
    expect(queue.enqueue).toHaveBeenCalledWith("look at this", [{ name: "screenshot.png", type: "image/png" }], undefined);
  });

  it("Ctrl+Shift+Enter sends now with its attachments", () => {
    const queue = queueFixture();
    render(
      <ComposerQueueContext.Provider value={queue}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );

    fireEvent.change(field(), { target: { value: "right now" } });
    fireEvent.keyDown(field(), { key: "Enter", ctrlKey: true, shiftKey: true });

    expect(queue.sendNow).toHaveBeenCalledWith("right now", [{ name: "screenshot.png", type: "image/png" }], undefined);
    expect(queue.enqueue).not.toHaveBeenCalled();
  });

  it("offers Send beside Stop once there is something to send, and its tip names every way to send", () => {
    const queue = { ...queueFixture(), queue: [] };
    render(
      <ComposerQueueContext.Provider value={queue}>
        <ComposerPreview generating attachedFiles={[]} />
      </ComposerQueueContext.Provider>,
    );
    expect(screen.queryByRole("button", { name: "Send" })).toBeNull();

    fireEvent.change(field(), { target: { value: "in euros please" } });
    const send = screen.getByRole("button", { name: "Send" });
    expect(send.title.split("\n")).toEqual([
      "Enter: Add to this reply",
      "Ctrl+Enter: Send after this reply",
      "Ctrl+Shift+Enter: Stop this reply and send now",
    ]);
    expect(screen.getByRole("button", { name: /^Stop/ })).toBeTruthy();

    fireEvent.click(send);
    expect(queue.steer).toHaveBeenCalledWith("in euros please");
    expect(screen.queryByRole("button", { name: "Send" })).toBeNull();
  });

  it("takes a double-click on Send as one click, whatever moves to its place", () => {
    render(
      <ComposerQueueContext.Provider value={{ ...queueFixture(), queue: [] }}>
        <ComposerPreview generating attachedFiles={[]} />
      </ComposerQueueContext.Provider>,
    );
    const modelButton = () => document.querySelector("[data-model-button]")!;
    fireEvent.change(field(), { target: { value: "in euros please" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }), { detail: 1 });
    fireEvent.click(modelButton(), { detail: 2 });
    expect(modelButton().getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(modelButton(), { detail: 1 });
    expect(modelButton().getAttribute("aria-expanded")).toBe("true");
  });

  it("says that a message with files waits for the end of the reply", () => {
    render(
      <ComposerQueueContext.Provider value={{ ...queueFixture(), queue: [] }}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );
    expect(screen.getByRole("button", { name: "Send" }).title).toBe("Enter: Send after this reply\nCtrl+Shift+Enter: Stop this reply and send now");
  });

  it("keeps the Stop button while a reply runs", () => {
    render(
      <ComposerQueueContext.Provider value={queueFixture()}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );

    expect(screen.getByRole("button", { name: /^Stop/ })).toBeTruthy();
  });

  it("shows nothing of the queue in the message box while a reply runs and nothing waits", () => {
    render(
      <ComposerQueueContext.Provider value={{ ...queueFixture(), queue: [], pendingSteers: [] }}>
        <ComposerPreview generating attachedFiles={[]} />
      </ComposerQueueContext.Provider>,
    );

    expect(document.querySelector("form section")).toBeNull();
    expect(screen.queryByRole("button", { name: /next turn/i })).toBeNull();
  });

  it("offers Send now on a message that waits", () => {
    render(
      <ComposerQueueContext.Provider value={queueFixture()}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );

    const rows = [...document.querySelectorAll<HTMLElement>("form li")];
    expect(rows).toHaveLength(2);
    rows.forEach((row) => expect(within(row).getByRole("button", { name: "Send now" })).toBeTruthy());
  });

  it.each([
    ["steer", {}],
    ["enqueue", { ctrlKey: true }],
    ["sendNow", { ctrlKey: true, shiftKey: true }],
  ] as const)("the key for %s does its job and leaves the field ready to type", (job, keys) => {
    const queue = queueFixture();
    render(
      <ComposerQueueContext.Provider value={queue}>
        <ComposerPreview generating attachedFiles={[]} />
      </ComposerQueueContext.Provider>,
    );
    fireEvent.change(field(), { target: { value: "one more thing" } });
    fireEvent.keyDown(field(), { key: "Enter", ...keys });
    expect(field().value).toBe("");
    expect((["steer", "enqueue", "sendNow"] as const).filter((call) => vi.mocked(queue[call]).mock.calls.length > 0)).toEqual([job]);
  });

  it("a press on a send button does not take the focus from the field", () => {
    render(
      <ComposerQueueContext.Provider value={queueFixture()}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );
    for (const button of screen.getAllByRole("button", { name: /^Send now/ })) expect(fireEvent.mouseDown(button)).toBe(false);
  });

  it("the keys do nothing until there is something to send", () => {
    const queue = queueFixture();
    render(
      <ComposerQueueContext.Provider value={queue}>
        <ComposerPreview generating attachedFiles={[]} />
      </ComposerQueueContext.Provider>,
    );
    for (const keys of [{}, { ctrlKey: true }, { ctrlKey: true, shiftKey: true }]) {
      fireEvent.keyDown(field(), { key: "Enter", ...keys });
    }
    fireEvent.change(field(), { target: { value: "  " } });
    for (const keys of [{}, { ctrlKey: true }, { ctrlKey: true, shiftKey: true }]) {
      fireEvent.keyDown(field(), { key: "Enter", ...keys });
    }
    expect(queue.steer).not.toHaveBeenCalled();
    expect(queue.enqueue).not.toHaveBeenCalled();
    expect(queue.sendNow).not.toHaveBeenCalled();

    fireEvent.change(field(), { target: { value: "words" } });
    fireEvent.keyDown(field(), { key: "Enter" });
    expect(queue.steer).toHaveBeenCalledWith("words");
  });

  it("shows every control of a waiting message without hovering", () => {
    const queue = { ...queueFixture(), pendingSteers: ["use tabs"], unsteer: vi.fn(() => true) };
    render(
      <ComposerQueueContext.Provider value={queue}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );
    const rows = [...document.querySelectorAll<HTMLElement>("form li")];
    expect(rows).toHaveLength(3);
    rows.forEach((row, index) => {
      for (const name of ["Send now", index === 0 ? "Take back and edit" : "Edit", "Remove from queue"]) {
        expect(within(row).getByRole("button", { name }).closest(".opacity-0")).toBeNull();
      }
    });
  });

  it("sends or removes a note for the next turn, unless the turn has just read it", () => {
    const queue = { ...queueFixture(), pendingSteers: ["use tabs", "keep it short"], unsteer: vi.fn(() => true) };
    render(
      <ComposerQueueContext.Provider value={queue}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );
    const note = within(document.querySelectorAll<HTMLElement>("form li[data-steer]")[1]);

    fireEvent.click(note.getByRole("button", { name: "Remove from queue" }));
    expect(queue.unsteer).toHaveBeenLastCalledWith(1);
    expect(queue.sendNow).not.toHaveBeenCalled();

    fireEvent.click(note.getByRole("button", { name: "Send now" }));
    expect(queue.sendNow).toHaveBeenCalledExactlyOnceWith("keep it short");

    queue.unsteer.mockReturnValue(false);
    fireEvent.click(note.getByRole("button", { name: "Send now" }));
    expect(queue.sendNow).toHaveBeenCalledTimes(1);
  });

  it("renders each queued message with its controls", () => {
    const queue = queueFixture();
    render(
      <ComposerQueueContext.Provider value={queue}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );

    expect(screen.getByText("first note")).toBeTruthy();
    fireEvent.click(screen.getAllByRole("button", { name: "Send now" })[1]);
    expect(queue.sendQueuedNow).toHaveBeenCalledWith("b");
    fireEvent.click(screen.getAllByRole("button", { name: "Remove from queue" })[1]);
    expect(queue.removeQueued).toHaveBeenCalledWith("b");
  });
});

describe("Double-clicks on controls that move under the pointer", () => {
  it("the second click of a double-click on Send does not stop the turn it started", () => {
    const onStop = vi.fn();
    function Chat() {
      const [generating, setGenerating] = useState(false);
      return <ComposerPreview generating={generating} attachedFiles={[]} onSendMessage={() => setGenerating(true)} onStopGeneration={onStop} />;
    }
    render(
      <ComposerQueueContext.Provider value={queueFixture()}>
        <Chat />
      </ComposerQueueContext.Provider>,
    );

    fireEvent.change(field(), { target: { value: "hello" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }), { detail: 1 });
    const stop = screen.getByRole("button", { name: /^Stop/ });
    fireEvent.click(stop, { detail: 2 });
    expect(onStop).not.toHaveBeenCalled();

    fireEvent.click(stop, { detail: 1 });
    fireEvent.click(stop, { detail: 0 });
    expect(onStop).toHaveBeenCalledTimes(2);
  });

  it("the second click of a double-click on Send now does not send the row that slid up", () => {
    const sent: string[] = [];
    function Chat() {
      const [queue, setQueue] = useState(queueFixture().queue);
      const value = { ...queueFixture(), queue, sendQueuedNow: (id: string) => { sent.push(id); setQueue((q) => q.filter((m) => m.id !== id)); } };
      return (
        <ComposerQueueContext.Provider value={value}>
          <ComposerPreview generating />
        </ComposerQueueContext.Provider>
      );
    }
    render(<Chat />);

    fireEvent.click(screen.getAllByRole("button", { name: "Send now" })[0], { detail: 1 });
    fireEvent.click(screen.getAllByRole("button", { name: "Send now" })[0], { detail: 2 });
    expect(sent).toEqual(["a"]);
    expect(screen.getByText("second note")).toBeTruthy();
  });
});

describe("Queue card", () => {
  it("Alt+ArrowDown on a focused row moves it one place", () => {
    const queue = queueFixture();
    render(
      <ComposerQueueContext.Provider value={queue}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );

    const row = screen.getByText("first note").closest("li") as HTMLElement;
    fireEvent.keyDown(row, { key: "ArrowDown", altKey: true });

    expect(queue.moveQueued).toHaveBeenCalledWith("a", 1);
  });

  it("dropping a row on another moves it by the distance between them", () => {
    const queue = queueFixture();
    render(
      <ComposerQueueContext.Provider value={queue}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );

    const first = screen.getByText("first note").closest("li") as HTMLElement;
    const second = screen.getByText("second note").closest("li") as HTMLElement;
    fireEvent.dragStart(first);
    fireEvent.drop(second);

    expect(queue.moveQueued).toHaveBeenCalledWith("a", 1);
  });

  it("Clear removes every queued message", () => {
    const queue = queueFixture();
    render(
      <ComposerQueueContext.Provider value={queue}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Clear" }));

    expect(queue.removeQueued).toHaveBeenCalledWith("a");
    expect(queue.removeQueued).toHaveBeenCalledWith("b");
  });

  it("counts next-turn notes together with queued messages so the header matches the rows", () => {
    const queue = { ...queueFixture(), pendingSteers: ["use tabs"], unsteer: vi.fn(() => true) };
    render(
      <ComposerQueueContext.Provider value={queue}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );

    expect(document.querySelectorAll("form li")).toHaveLength(3);
    expect(screen.getByText("Queued · 3")).toBeTruthy();
  });

  it("clears next-turn notes and offers only those back that the reply had not read", () => {
    const queue = {
      ...queueFixture(),
      queue: [],
      pendingSteers: ["use tabs", "keep it short"],
      unsteer: vi.fn((index: number) => index > 0),
      onCleared: vi.fn(),
    };
    render(
      <ComposerQueueContext.Provider value={queue}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );

    expect(screen.getByText("Queued · 2")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Clear" }));

    expect(queue.onCleared).toHaveBeenCalledExactlyOnceWith([], ["keep it short"]);
  });
});

describe("Composer queue editing", () => {
  it("puts the cursor at the end when Edit is clicked or ArrowUp opens the last waiting message", () => {
    render(
      <ComposerQueueContext.Provider value={queueFixture()}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );
    fireEvent.click(screen.getAllByRole("button", { name: "Edit" })[0]);
    let editor = screen.getByRole("textbox", { name: "Edit" }) as HTMLTextAreaElement;
    expect(editor.value).toBe("first note");
    expect(editor.selectionStart).toBe(editor.value.length);
    expect(editor.selectionEnd).toBe(editor.value.length);
    cleanup();

    render(
      <ComposerQueueContext.Provider value={queueFixture()}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );
    fireEvent.keyDown(field(), { key: "ArrowUp" });
    editor = screen.getByRole("textbox", { name: "Edit" }) as HTMLTextAreaElement;
    expect(editor.value).toBe("second note");
    expect(editor.selectionStart).toBe(editor.value.length);
    expect(editor.selectionEnd).toBe(editor.value.length);
  });

  it("ArrowUp in an empty composer edits the last queued message, Enter saves", () => {
    const queue = queueFixture();
    render(
      <ComposerQueueContext.Provider value={queue}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );

    fireEvent.keyDown(field(), { key: "ArrowUp" });
    const editor = screen.getByRole("textbox", { name: "Edit" }) as HTMLTextAreaElement;
    expect(editor.value).toBe("second note");

    fireEvent.change(editor, { target: { value: "reworded" } });
    fireEvent.keyDown(editor, { key: "Enter" });

    expect(queue.editQueued).toHaveBeenCalledWith("b", "reworded", undefined);
    expect(screen.queryByRole("textbox", { name: "Edit" })).toBeNull();
  });

  it("Escape cancels an edit without saving", () => {
    const queue = queueFixture();
    render(
      <ComposerQueueContext.Provider value={queue}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );

    fireEvent.click(screen.getAllByRole("button", { name: "Edit" })[0]);
    const editor = screen.getByRole("textbox", { name: "Edit" });
    fireEvent.change(editor, { target: { value: "discarded" } });
    fireEvent.keyDown(editor, { key: "Escape" });

    expect(queue.editQueued).not.toHaveBeenCalled();
    expect(screen.queryByRole("textbox", { name: "Edit" })).toBeNull();
    expect(screen.getByText("first note")).toBeTruthy();
  });

  it("lists what waits without the ways to send while this chat's own turn has not begun", () => {
    render(
      <ComposerQueueContext.Provider value={{ ...queueFixture(), running: false }}>
        <ComposerPreview generating attachedFiles={[]} />
      </ComposerQueueContext.Provider>,
    );

    expect(screen.getByText("first note")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /^Add to the queue/ })).toBeNull();
  });

  it("ignores a queue bound to another chat", () => {
    render(
      <ComposerQueueContext.Provider value={{ ...queueFixture(), chatId: "elsewhere" }}>
        <ComposerPreview generating />
      </ComposerQueueContext.Provider>,
    );

    expect(screen.queryByText("first note")).toBeNull();
    expect(screen.queryByText("Ctrl+Enter")).toBeNull();
  });
});
