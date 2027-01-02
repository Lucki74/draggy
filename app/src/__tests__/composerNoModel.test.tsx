// @vitest-environment jsdom
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";

/** On a first run with no model, the composer says why it cannot send and where to get one. */

afterEach(() => {
  cleanup();
  Reflect.deleteProperty(window, "draggy");
});

describe("the composer with no model loaded", () => {
  it("explains itself, keeps Send disabled and links to Models", () => {
    const onOpenSettings = vi.fn();
    render(<ComposerPreview model="" onOpenSettings={onOpenSettings} />);

    const field = screen.getByRole("textbox") as HTMLTextAreaElement;
    expect(field.placeholder).toBe("Load a model to send messages");
    fireEvent.change(field, { target: { value: "hello" } });
    expect((screen.getByRole("button", { name: "Send" }) as HTMLButtonElement).disabled).toBe(true);

    fireEvent.click(screen.getByRole("button", { name: "Open Models" }));
    expect(onOpenSettings).toHaveBeenCalledWith("models");
  });

  it("sends /image to the chat model as an instruction", () => {
    const onSendMessage = vi.fn();
    render(<ComposerPreview onSendMessage={onSendMessage} />);

    fireEvent.change(screen.getByRole("textbox"), { target: { value: "/image a dragon" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    expect(onSendMessage).toHaveBeenCalledWith("Generate an image: a dragon", expect.anything(), undefined);
  });

  it("says nothing once a model is loaded", () => {
    render(<ComposerPreview />);
    expect(screen.queryByRole("button", { name: "Open Models" })).toBeNull();
  });
});

describe("Enter with no model chosen", () => {
  const field = () => screen.getByRole("textbox") as HTMLTextAreaElement;
  const menu = () => screen.queryByRole("dialog", { name: "Model" });
  const typeAndEnter = (text: string) => {
    field().focus();
    fireEvent.change(field(), { target: { value: text } });
    fireEvent.keyDown(field(), { key: "Enter" });
  };

  it("opens the model menu when Enter is pressed without a model", () => {
    const onSendMessage = vi.fn();
    render(<ComposerPreview model="" onSendMessage={onSendMessage} attachedFiles={[]} />);
    typeAndEnter("hello");
    expect(menu()).toBeTruthy();
    expect(field().value).toBe("hello");
    expect(onSendMessage).not.toHaveBeenCalled();
  });

  it("opens it for a file without text too", () => {
    const onSendMessage = vi.fn();
    const clearAttachments = vi.fn();
    render(
      <ComposerPreview model="" onSendMessage={onSendMessage} clearAttachments={clearAttachments} attachedFiles={[{ name: "notes.txt", type: "text/plain", content: "buy milk" }]} />,
    );
    typeAndEnter("");
    expect(menu()).toBeTruthy();
    expect(onSendMessage).not.toHaveBeenCalled();
    expect(clearAttachments).not.toHaveBeenCalled();
  });

  it("does nothing with an empty box", () => {
    render(<ComposerPreview model="" attachedFiles={[]} />);
    typeAndEnter("  ");
    expect(menu()).toBeNull();
  });

  it("does nothing while a model is still downloading", () => {
    const onSendMessage = vi.fn();
    render(<ComposerPreview model="" unavailable="Still downloading" onSendMessage={onSendMessage} attachedFiles={[]} />);
    typeAndEnter("hello");
    expect(menu()).toBeNull();
    expect(field().value).toBe("hello");
    expect(onSendMessage).not.toHaveBeenCalled();
  });

  it("sends with the next Enter once a model is picked", async () => {
    Object.assign(window, { draggy: { gguf: { listModels: async () => [{ filename: "a.gguf", size: 1 }] } } });
    const onSendMessage = vi.fn();
    const FirstRun = () => {
      const [model, setModel] = useState("");
      return <ComposerPreview model={model} onSelectModel={setModel} onSendMessage={onSendMessage} attachedFiles={[]} />;
    };
    render(<FirstRun />);
    typeAndEnter("hello");
    const choice = () => document.querySelector<HTMLElement>('[data-model-choice="a.gguf"]');
    await waitFor(() => expect(choice()).toBeTruthy());
    choice()!.focus();
    fireEvent.click(choice()!);
    expect(menu()).toBeNull();
    expect(document.activeElement).toBe(field());
    fireEvent.keyDown(document.activeElement!, { key: "Enter" });
    expect(onSendMessage).toHaveBeenCalledWith("hello", [], undefined);
  });

  it("goes back to the message box on Escape", () => {
    render(<ComposerPreview model="" attachedFiles={[]} />);
    typeAndEnter("hello");
    fireEvent.keyDown(field(), { key: "Escape" });
    expect(menu()).toBeNull();
    expect(document.activeElement).toBe(field());
  });

  it("leaves the focus on the model button when that opened the menu", () => {
    render(<ComposerPreview model="" attachedFiles={[]} />);
    // Opened by Enter once before, which must not stick.
    typeAndEnter("hello");
    fireEvent.keyDown(field(), { key: "Escape" });
    const button = document.querySelector<HTMLElement>("[data-model-button]")!;
    button.focus();
    fireEvent.click(button);
    expect(menu()).toBeTruthy();
    fireEvent.keyDown(button, { key: "Escape" });
    expect(document.activeElement).toBe(button);
  });

  it("opens no menu by itself when the model goes away while a message waits for its file", () => {
    const onSendMessage = vi.fn();
    const reading = [{ name: "notes.txt", isMedia: false, takenOut: new AbortController() }];
    const notes = [{ name: "notes.txt", type: "text/plain", content: "buy milk" }];
    const { rerender } = render(<ComposerPreview reading={reading} onSendMessage={onSendMessage} attachedFiles={[]} />);
    typeAndEnter("hello");
    rerender(<ComposerPreview model="" reading={reading} onSendMessage={onSendMessage} attachedFiles={[]} />);
    rerender(<ComposerPreview model="" onSendMessage={onSendMessage} attachedFiles={notes} />);
    expect(menu()).toBeNull();
    expect(onSendMessage).not.toHaveBeenCalled();
    fireEvent.keyDown(field(), { key: "Enter" });
    expect(menu()).toBeTruthy();
  });

  it("opens the menu for /image only when a picture could be drawn", () => {
    const { rerender } = render(<ComposerPreview model="" imageReady={false} attachedFiles={[]} />);
    typeAndEnter("/image a dragon");
    expect(menu()).toBeNull();
    expect(screen.getAllByRole("status").some((line) => line.textContent?.includes("image model"))).toBe(true);
    rerender(<ComposerPreview model="" imageReady attachedFiles={[]} />);
    fireEvent.keyDown(field(), { key: "Enter" });
    expect(menu()).toBeTruthy();
    expect(field().value).toBe("/image a dragon");
  });
});
