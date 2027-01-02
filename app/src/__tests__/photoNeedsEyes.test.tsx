// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, createEvent, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import ChatScreen from "../ChatScreen";
import { ComposerQueueContext, type ComposerQueue } from "../chat/composerQueue";
import { updateDraft } from "../chat/composerDrafts";
import { defaultSettings } from "../app/settings";
import { forgetRemoteModelInfo } from "../llama";
import { translations } from "../translations";
import type { AppSettings, ChatSession, ProviderInstance, ProviderModel } from "../types";

const en = translations.en;
const SENTENCE = en.photoNeedsEyes;
const CHOOSE = en.chooseSeeingModel;

/** Starts as a PNG does: any other picture would be drawn again, which needs a canvas. */
const PIXELS = "\x89PNG\r\n\x1a\n";
const photo = (name = "cat.png") => new File([Uint8Array.from(PIXELS, (char) => char.charCodeAt(0))], name, { type: "image/png" });
const notes = () => new File(["buy milk"], "notes.txt", { type: "text/plain" });

const GB = 1024 ** 3;
const local = (filename: string, ...extra: string[]) => ({ filename, size: 5 * GB, capabilities: ["completion", "tools", ...extra] });
const onlyBlind = [local("blind.gguf")];
/** More than the 8 GB card and 16 GB of memory of the computer in these tests. */
const huge = { ...local("huge.gguf", "vision"), size: 60 * GB };
const instance = (id: string, label: string, over: Partial<ProviderInstance> = {}) =>
  ({ id, type: id, label, name: id, kind: "cloud", enabled: true, pinnedModels: ["seer"], hasKey: true, needsKey: true, ...over }) as ProviderInstance;
const seer = (id: string, over: Partial<ProviderModel> = {}) =>
  ({ id: "seer", ref: `@${id}/seer`, name: "Seer", capabilities: ["completion", "vision"], cloud: true, pinned: true, ...over }) as ProviderModel;

interface World {
  installed?: ReturnType<typeof local>[];
  loaded?: string;
  instances?: ProviderInstance[];
  /** By provider id; one that is missing here refuses to list its models. */
  models?: Record<string, ProviderModel[]>;
  picked?: File[];
}

function world({ installed = [local("blind.gguf"), local("eyes.gguf", "vision")], loaded = "blind.gguf", instances = [], models = {}, picked }: World = {}) {
  const files = picked?.map((file) => ({ name: file.name, path: `/home/me/${file.name}`, size: PIXELS.length }));
  const start = vi.fn();
  (window as unknown as { draggy: unknown }).draggy = {
    getSystemSpecs: async () => ({ cpu: "AMD", ram: 16, vram: 8 }),
    gguf: { listModels: async () => installed, status: async () => ({ running: true, model: `/models/${loaded}` }), start },
    providers: {
      list: async () => instances,
      models: async (id: string) => (models[id] ? { success: true, models: models[id] } : { success: false }),
    },
    ...(files && { video: { pick: async () => ({ success: true, files }), readPicked: async () => ({ success: true, data: btoa(PIXELS) }) } }),
  };
  return { start };
}

function mount({ model = "blind.gguf", generating = false, queue }: { model?: string; generating?: boolean; queue?: ComposerQueue } = {}) {
  const onSendMessage = vi.fn();
  const onSelectModel = vi.fn();
  const noop = () => {};
  let choose: (name: string) => void = noop;
  function Screen() {
    const [current, setCurrent] = useState(model);
    const [settings, setSettings] = useState<AppSettings>(defaultSettings);
    choose = setCurrent;
    return (
      <ComposerQueueContext.Provider value={queue ?? null}>
        <ChatScreen
          model={current}
          chat={{ id: "c1", title: "", messages: [], updatedAt: 0, isGenerating: generating } as unknown as ChatSession}
          surface="chat"
          settings={settings}
          onPatchSettings={(patch) => setSettings((before) => ({ ...before, ...patch }))}
          onSendMessage={onSendMessage}
          onRegenerate={noop}
          onSwitchVersion={noop}
          onEditMessage={noop}
          onStopGeneration={noop}
          onContinueGeneration={noop}
          onSelectModel={(name) => {
            onSelectModel(name);
            setCurrent(name);
          }}
          onOpenSettings={noop}
          onNewChat={noop}
        />
      </ComposerQueueContext.Provider>
    );
  }
  render(<Screen />);
  return { onSendMessage, onSelectModel, pickByHand: (name: string) => act(() => choose(name)) };
}

const field = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: en.messageModel });
const paste = (...files: File[]) => {
  const event = createEvent.paste(field(), { clipboardData: { items: files.map((file) => ({ kind: "file", getAsFile: () => file })) } });
  fireEvent(field(), event);
};
const sendButton = () => screen.getByRole<HTMLButtonElement>("button", { name: en.send });

beforeEach(() => {
  vi.stubGlobal("Image", class { decode = async () => {}; });
  vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: () => "blob:photo", revokeObjectURL: () => {} }));
  forgetRemoteModelInfo();
});

afterEach(() => {
  cleanup();
  act(() => updateDraft("draft_new_chat", () => ({ text: "", files: [] })));
  delete (window as unknown as { draggy?: unknown }).draggy;
  vi.unstubAllGlobals();
});

describe("a photo and a model that cannot see", () => {
  it.each([
    ["pasted", () => paste(photo())],
    ["dropped", () => fireEvent.drop(field(), { dataTransfer: { types: ["Files"], files: [photo()] } })],
    [
      "picked",
      async () => {
        fireEvent.click(screen.getByRole("button", { name: en.composerAdd }));
        fireEvent.click(await screen.findByRole("menuitem", { name: en.addFiles }));
      },
    ],
  ])("keeps a %s photo in the message box and says why it cannot go yet", async (_how, add) => {
    world({ picked: [photo()] });
    mount();
    await add();
    expect(await screen.findByText(SENTENCE)).toBeTruthy();
    expect(screen.getByRole("img", { name: "cat.png" })).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("attaches a copied picture on Linux, where the paste itself names no file", async () => {
    vi.stubGlobal("navigator", {
      userAgent: "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
      clipboard: { read: async () => [{ types: ["text/html", "image/png"], getType: async () => photo() }] },
    });
    world();
    mount();
    const pasteText = (text: string) => fireEvent.paste(field(), { clipboardData: { items: [], getData: (type: string) => (type === "text/plain" ? text : "") } });
    // Cells of a spreadsheet come with a picture of them, and are meant as text.
    pasteText("12\t40");
    await act(async () => {});
    expect(screen.queryByText(SENTENCE)).toBeNull();
    pasteText("");
    expect(await screen.findByRole("img", { name: "image.png" })).toBeTruthy();
  });

  it("offers photos in the file picker whatever the model can do", async () => {
    world();
    mount();
    paste(photo());
    await screen.findByText(SENTENCE);
    expect(document.querySelector('input[type="file"]')?.getAttribute("accept")).toContain(".png");
  });

  it("says what to save an iPhone photo as where the web view cannot read it", async () => {
    vi.stubGlobal("Image", class { decode = async () => { throw new Error("The source image cannot be decoded."); }; });
    world();
    mount();
    paste(photo("IMG_0001.HEIC"));
    expect(await screen.findByText(/save IMG_0001\.HEIC as \.jpg and attach that/)).toBeTruthy();
    expect(screen.queryByRole("img", { name: "IMG_0001.HEIC" })).toBeNull();
  });

  it("says it once for several photos, and keeps a document beside them", async () => {
    world();
    mount();
    paste(photo("one.png"), notes(), photo("two.png"));
    expect(await screen.findByRole("img", { name: "two.png" })).toBeTruthy();
    expect(screen.getAllByText(SENTENCE)).toHaveLength(1);
    expect(screen.getByRole("img", { name: "one.png" })).toBeTruthy();
    expect(screen.getByText("notes.txt")).toBeTruthy();
  });

  it("says nothing about a document alone", async () => {
    world();
    const { onSendMessage } = mount();
    paste(notes());
    await screen.findByText("notes.txt");
    expect(screen.queryByText(SENTENCE)).toBeNull();
    fireEvent.click(sendButton());
    await waitFor(() => expect(onSendMessage).toHaveBeenCalledTimes(1));
  });

  it("is not sent by Enter or by the button, and the question stays", async () => {
    world();
    const { onSendMessage } = mount();
    fireEvent.change(field(), { target: { value: "What is this?" } });
    paste(photo());
    await screen.findByText(SENTENCE);
    fireEvent.keyDown(field(), { key: "Enter" });
    expect(sendButton().disabled).toBe(true);
    expect(onSendMessage).not.toHaveBeenCalled();
    expect(field().value).toBe("What is this?");
  });

  it("is not queued behind a running reply either", async () => {
    world();
    const queue = { chatId: "c1", running: true, queue: [], enqueue: vi.fn(), steer: vi.fn(), sendNow: vi.fn(), editQueued: vi.fn(), removeQueued: vi.fn(), moveQueued: vi.fn(), sendQueuedNow: vi.fn() };
    mount({ generating: true, queue });
    paste(photo());
    await screen.findByText(SENTENCE);
    fireEvent.keyDown(field(), { key: "Enter" });
    fireEvent.keyDown(field(), { key: "Enter", ctrlKey: true });
    fireEvent.keyDown(field(), { key: "Enter", ctrlKey: true, shiftKey: true });
    for (const send of [queue.enqueue, queue.steer, queue.sendNow]) expect(send).not.toHaveBeenCalled();
  });

  it("lets go of the sentence once the last photo is removed", async () => {
    world();
    mount();
    paste(photo("one.png"), photo("two.png"));
    await screen.findByRole("img", { name: "two.png" });
    fireEvent.click(screen.getAllByRole("button", { name: "Remove" })[0]);
    expect(screen.getByText(SENTENCE)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    expect(screen.queryByText(SENTENCE)).toBeNull();
  });

  it("comes with a sentence a screen reader announces and finds again from the message field", async () => {
    world();
    mount();
    paste(photo());
    const sentence = await screen.findByText(SENTENCE);
    expect(sentence.getAttribute("role")).toBe("status");
    expect(field().getAttribute("aria-describedby")).toBe(sentence.id);
  });
});

describe("the way to a model that sees", () => {
  const anthropic = instance("anthropic", "Anthropic");

  it("switches with one click, keeps photo and question, and then sends both", async () => {
    world({ installed: onlyBlind, instances: [anthropic], models: { anthropic: [seer("anthropic")] } });
    const { onSelectModel, onSendMessage } = mount();
    fireEvent.change(field(), { target: { value: "What is this?" } });
    paste(photo());
    const button = await screen.findByRole("button", { name: "Switch to Seer (Anthropic, Cloud)" });
    expect(onSelectModel).not.toHaveBeenCalled();

    fireEvent.click(button);
    expect(onSelectModel).toHaveBeenCalledWith("@anthropic/seer");
    await waitFor(() => expect(screen.queryByText(SENTENCE)).toBeNull());
    expect(document.activeElement).toBe(field());
    fireEvent.click(sendButton());
    expect(onSendMessage).toHaveBeenCalledWith("What is this?", [expect.objectContaining({ name: "cat.png", type: "image/png" })], undefined);
  });

  it("prefers the model that is loaded here to one that is only installed", async () => {
    const installed = [local("blind.gguf"), local("asleep.gguf", "vision"), local("eyes.gguf", "vision")];
    world({ installed, loaded: "eyes.gguf", instances: [anthropic], models: { anthropic: [seer("anthropic")] } });
    mount();
    paste(photo());
    expect(await screen.findByRole("button", { name: "Switch to eyes" })).toBeTruthy();
  });

  it("prefers an installed model to the cloud, and loads it only once the message is sent", async () => {
    const { start } = world({ instances: [anthropic], models: { anthropic: [seer("anthropic")] } });
    const { onSelectModel } = mount();
    paste(photo());
    fireEvent.click(await screen.findByRole("button", { name: "Switch to eyes" }));
    expect(onSelectModel).toHaveBeenCalledWith("eyes.gguf");
    expect(start).not.toHaveBeenCalled();
  });

  it("skips an installed model that is too large for this computer", async () => {
    world({ installed: [local("blind.gguf"), huge], instances: [anthropic], models: { anthropic: [seer("anthropic")] } });
    mount();
    paste(photo());
    expect(await screen.findByRole("button", { name: "Switch to Seer (Anthropic, Cloud)" })).toBeTruthy();
  });

  it("prefers a server on this computer to a model that is only installed", async () => {
    const ollama = instance("ollama", "Ollama", { kind: "local", hasKey: false, needsKey: false });
    world({ instances: [ollama], models: { ollama: [seer("ollama", { cloud: false })] } });
    mount();
    paste(photo());
    expect(await screen.findByRole("button", { name: "Switch to Seer (Ollama)" })).toBeTruthy();
  });

  it("stays with the provider the chat already uses", async () => {
    const mine = instance("openai", "OpenAI", { pinnedModels: ["text", "seer"] });
    const text = seer("openai", { id: "text", ref: "@openai/text", name: "Text", capabilities: ["completion"] });
    world({ loaded: "eyes.gguf", instances: [anthropic, mine], models: { anthropic: [seer("anthropic")], openai: [text, seer("openai")] } });
    mount({ model: "@openai/text" });
    paste(photo());
    expect(await screen.findByRole("button", { name: "Switch to Seer (OpenAI, Cloud)" })).toBeTruthy();
  });

  it.each([
    ["is signed out", instance("anthropic", "Anthropic"), {}],
    ["has no key", instance("openrouter", "OpenRouter", { hasKey: false }), { openrouter: [seer("openrouter")] }],
    ["is switched off", instance("anthropic", "Anthropic", { enabled: false }), { anthropic: [seer("anthropic")] }],
  ])("does not offer a provider that %s", async (_state, provider, models) => {
    world({ installed: onlyBlind, instances: [provider], models });
    mount();
    paste(photo());
    expect(await screen.findByRole("button", { name: CHOOSE })).toBeTruthy();
  });

  it("opens the model menu with only the models that see when none is ready, and loads nothing", async () => {
    const { start } = world({ installed: [local("blind.gguf"), huge] });
    const { onSelectModel } = mount();
    paste(photo());
    fireEvent.click(await screen.findByRole("button", { name: CHOOSE }));
    const menu = screen.getByRole("dialog", { name: CHOOSE });
    const choice = await within(menu).findByRole("button", { name: /^huge/ });
    expect(within(menu).queryByRole("button", { name: /^blind/ })).toBeNull();
    expect(menu.contains(document.activeElement)).toBe(true);
    expect(onSelectModel).not.toHaveBeenCalled();
    expect(start).not.toHaveBeenCalled();

    fireEvent.click(choice);
    expect(onSelectModel).toHaveBeenCalledWith("huge.gguf");
    await waitFor(() => expect(screen.queryByText(SENTENCE)).toBeNull());
    expect(screen.getByRole("img", { name: "cat.png" })).toBeTruthy();
  });

  it("says in the menu that no model sees, and still lists all of them from the model button", async () => {
    world({ installed: onlyBlind });
    mount();
    paste(photo());
    fireEvent.click(await screen.findByRole("button", { name: CHOOSE }));
    expect(screen.getByText(en.noSeeingModels)).toBeTruthy();
    fireEvent.keyDown(document.body, { key: "Escape" });
    fireEvent.keyDown(window, { key: "I", ctrlKey: true, shiftKey: true });
    expect(await within(screen.getByRole("dialog", { name: en.model })).findByRole("button", { name: /^blind/ })).toBeTruthy();
  });

  it("needs no button once a model that sees is chosen by hand, and says it again on the way back", async () => {
    world();
    const { pickByHand } = mount();
    paste(photo());
    await screen.findByText(SENTENCE);
    pickByHand("eyes.gguf");
    await waitFor(() => expect(screen.queryByText(SENTENCE)).toBeNull());
    pickByHand("blind.gguf");
    expect(await screen.findByText(SENTENCE)).toBeTruthy();
    expect(screen.getByRole("img", { name: "cat.png" })).toBeTruthy();
  });

  it("takes the photo without a word when Draggy does not know what the model can do", async () => {
    world();
    const { onSendMessage } = mount({ model: "mystery.gguf" });
    paste(photo());
    await screen.findByRole("img", { name: "cat.png" });
    expect(screen.queryByText(SENTENCE)).toBeNull();
    fireEvent.click(sendButton());
    expect(onSendMessage).toHaveBeenCalledTimes(1);
  });
});
