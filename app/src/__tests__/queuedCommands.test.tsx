// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import App from "../App";
import type { AgentRequest, AgentResult } from "../agent/agentLoop";
import type { CustomCommand } from "../chat/customCommands";
import { SETTINGS_KEY } from "../storage";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import { FIRST_LOAD } from "./helpers/waits";

const turns = vi.hoisted(() => [] as { request: AgentRequest; resolve: (result: AgentResult) => void }[]);

vi.mock("../agent/agentLoop", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../agent/agentLoop")>()),
  runAgentTurn: (request: AgentRequest) =>
    new Promise<AgentResult>((resolve, reject) => {
      turns.push({ request, resolve });
      request.signal?.addEventListener("abort", () => reject(new DOMException("stopped", "AbortError")));
    }),
}));

const COMMANDS: CustomCommand[] = [
  { id: "review", kind: "command", source: "project", description: "", body: "Review $ARGUMENTS carefully." },
  { id: "helper", kind: "agent", source: "project", description: "", body: "Only look.", permissions: "plan" },
  { id: "broken", kind: "agent", source: "project", description: "", body: "Never runs.", permissions: "everything" },
];

vi.mock("../chat/customCommandStore", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../chat/customCommandStore")>()),
  getCustomCommands: () => COMMANDS,
  useCustomCommands: () => COMMANDS,
}));

const chooseFiles = vi.fn(async () => ({ success: false, cancelled: true }));
const field = () => document.querySelector("form textarea") as HTMLTextAreaElement;
const settle = () => act(async () => new Promise((resolve) => setTimeout(resolve, 20)));

async function type(line: string, keys: { ctrlKey?: boolean; shiftKey?: boolean } = {}) {
  fireEvent.change(field(), { target: { value: line } });
  await act(async () => fireEvent.keyDown(field(), { key: "Enter", ...keys }));
  await settle();
}

async function endTurn() {
  await act(async () => turns[turns.length - 1].resolve({ content: "Done.", steps: [], stopped: false } as unknown as AgentResult));
  await settle();
}

/** What the newest turn was asked, and the agent it runs as. */
function newest() {
  const { request } = turns[turns.length - 1];
  return { asked: request.messages[request.messages.length - 1].content, agent: request.agent };
}

describe("a command typed while a reply is written", () => {
  beforeEach(async () => {
    turns.length = 0;
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    installFakeDraggyApi();
    const { draggy } = window as unknown as { draggy: { sd: Record<string, unknown>; video: unknown } };
    const { sd } = draggy;
    chooseFiles.mockClear();
    draggy.video = { pick: chooseFiles };
    sd.status = async () => ({ success: true, installed: true, runner: null, runners: [], defaultRunner: null, model: "", models: [], ready: true });
    render(<App />);
    await screen.findByRole("radio", { name: "Chat" }, FIRST_LOAD);
    await settle();
  });

  afterEach(() => {
    cleanup();
    clearFakeDraggyApi();
    localStorage.clear();
  });

  it.each([
    ["Enter", {}],
    ["Ctrl+Enter", { ctrlKey: true }],
  ])("runs as it does when idle, sent with %s", async (_name, keys) => {
    await type("/review the login page");
    const idle = newest();
    expect(idle.asked).toBe("Review the login page carefully.");

    await type("/review the login page", keys);
    expect(turns).toHaveLength(1);
    expect(document.querySelector("form li")?.getAttribute("aria-label")).toBe("1. /review the login page");
    await endTurn();

    expect(turns).toHaveLength(2);
    expect(newest()).toEqual(idle);
    expect(document.querySelectorAll("form li")).toHaveLength(0);
  });

  it("runs as it does when idle, sent in place of the reply", async () => {
    await type("Hello");
    await type("/review the login page", { ctrlKey: true, shiftKey: true });
    expect(newest().asked).toBe("Review the login page carefully.");
  });

  it("keeps an agent to its own permissions", async () => {
    await type("/helper look around");
    const idle = newest();
    expect(idle.agent).toMatchObject({ id: "helper", permissions: "plan" });

    await type("/helper look around", { ctrlKey: true });
    await endTurn();
    expect(turns).toHaveLength(2);
    expect(newest()).toEqual(idle);
  });

  it("shows why an agent cannot run and queues nothing", async () => {
    await type("Hello");
    await type("/broken go", { ctrlKey: true });
    expect(screen.getByText(/unknown permission mode/)).toBeTruthy();
    await endTurn();
    expect(turns).toHaveLength(1);
  });

  it("shows the line as typed in the queue, and an edited one is expanded again", async () => {
    await type("Hello");
    await type("/review the login page", { ctrlKey: true });
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    const editor = screen.getByRole("textbox", { name: "Edit" }) as HTMLTextAreaElement;
    expect(editor.value).toBe("/review the login page");

    fireEvent.change(editor, { target: { value: "/review the sign-up page" } });
    await act(async () => fireEvent.keyDown(editor, { key: "Enter" }));
    await settle();
    expect(screen.getByText("/review the sign-up page")).toBeTruthy();
    await endTurn();
    expect(newest().asked).toBe("Review the sign-up page carefully.");
  });

  it("an agent line edited into plain text no longer runs as the agent", async () => {
    await type("Hello");
    await type("/helper look around", { ctrlKey: true });
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    const editor = screen.getByRole("textbox", { name: "Edit" });
    fireEvent.change(editor, { target: { value: "Just say hi" } });
    await act(async () => fireEvent.keyDown(editor, { key: "Enter" }));
    await settle();
    await endTurn();
    expect(newest()).toEqual({ asked: "Just say hi", agent: null });
  });

  it("asks for a picture with /image as it does when idle, however it is sent", async () => {
    await type("/image a cat");
    const idle = newest().asked;
    expect(idle).toBe("Generate an image: a cat");

    await type("/image a cat", { ctrlKey: true });
    await endTurn();
    expect(newest().asked).toBe(idle);

    await type("/image a cat", { ctrlKey: true, shiftKey: true });
    expect(turns).toHaveLength(3);
    expect(newest().asked).toBe(idle);

    // A note the reply never read is sent after it.
    await type("/image a cat");
    expect(turns).toHaveLength(3);
    await endTurn();
    expect(turns).toHaveLength(4);
    expect(newest().asked).toBe(idle);
  });

  it("asks for a picture when a queued message is edited into /image", async () => {
    await type("Hello");
    await type("later", { ctrlKey: true });
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    const editor = screen.getByRole("textbox", { name: "Edit" });
    fireEvent.change(editor, { target: { value: "/image a dog" } });
    await act(async () => fireEvent.keyDown(editor, { key: "Enter" }));
    await settle();
    await endTurn();
    expect(newest().asked).toBe("Generate an image: a dog");
  });

  it("leaves other text that starts with a slash as it is", async () => {
    await type("Hello");
    await type("/dev/null is a file", { ctrlKey: true });
    await endTurn();
    expect(newest().asked).toBe("/dev/null is a file");
    await type("/model of the bridge", { ctrlKey: true });
    await endTurn();
    expect(newest().asked).toBe("/model of the bridge");
  });

  describe.each([
    ["idle", false],
    ["during a reply", true],
  ])("a built-in command, %s", (_name, busy) => {
    let before: number;
    beforeEach(async () => {
      if (busy) await type("Hello");
      before = turns.length;
    });
    /** Nothing was sent, stopped or queued, and the box is free again. */
    const onlyRan = () => {
      expect(field().value).toBe("");
      expect(turns).toHaveLength(before);
      expect(document.querySelectorAll("form li")).toHaveLength(0);
      expect(Boolean(document.querySelector("[data-stop]"))).toBe(busy);
    };
    const modelChip = () => document.querySelector('form button[title*="Shift+I"]')!;

    it.each([
      ["Enter", {}],
      ["Ctrl+Enter", { ctrlKey: true }],
      ["Ctrl+Shift+Enter", { ctrlKey: true, shiftKey: true }],
    ])("/compact-limit sets the limit, sent with %s", async (_key, keys) => {
      await type("/compact-limit 20k", keys);
      expect(JSON.parse(localStorage.getItem(SETTINGS_KEY)!).compactLimit).toBe(20_000);
      onlyRan();
    });

    it("/compact-limit keeps a value it cannot read", async () => {
      await type("/compact-limit soon");
      expect(field().value).toBe("/compact-limit soon");
      expect(turns).toHaveLength(before);
    });

    it.each([
      ["picked from the list", "/model", {}],
      ["with a space after it", "/model ", {}],
      ["sent past the list", "/model", { ctrlKey: true, shiftKey: true }],
    ])("/model opens the model menu, %s", async (_how, line, keys) => {
      expect(modelChip().getAttribute("aria-expanded")).toBe("false");
      await type(line, keys);
      expect(modelChip().getAttribute("aria-expanded")).toBe("true");
      onlyRan();
    });

    it("/web switches web access", async () => {
      const pressed = () => screen.getByTestId("web-switch").getAttribute("aria-pressed");
      const was = pressed();
      await type("/web");
      expect(pressed()).not.toBe(was);
      await type("/web");
      expect(pressed()).toBe(was);
      onlyRan();
    });

    it("/think steps to the next thinking level", async () => {
      const level = () => screen.getByTestId("effort-gauge").getAttribute("aria-valuetext");
      expect(level()).toBe("Auto");
      await type("/think");
      expect(level()).toBe("Off");
      await type("/think");
      expect(level()).toBe("Low");
      onlyRan();
    });

    it("/files opens the file picker", async () => {
      await type("/files");
      expect(chooseFiles).toHaveBeenCalledOnce();
      onlyRan();
    });
  });
});
