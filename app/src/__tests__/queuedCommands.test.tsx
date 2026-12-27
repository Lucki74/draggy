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
    const { sd } = (window as unknown as { draggy: { sd: Record<string, unknown> } }).draggy;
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
    await type("/compact-limit 20k", { ctrlKey: true });
    await endTurn();
    expect(newest().asked).toBe("/compact-limit 20k");
  });
});
