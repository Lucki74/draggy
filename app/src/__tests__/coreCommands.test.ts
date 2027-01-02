import { afterEach, describe, expect, it, vi } from "vitest";
import { watchCoreCommands } from "../agent/coreCommands";
import { latestForeground } from "../tasks/taskStore";
import { agentBlocks } from "../terminal/terminalBus";

/** Under "core" the command tool runs in Rust: its events feed the terminal pane and the send-to-background
 * shortcut as `runInBox` feeds them under "web". */

type Listener = (event: never) => void;

function stubEvents() {
  const listeners: Record<string, Listener[]> = { start: [], output: [], end: [] };
  const on = (kind: string) => (callback: Listener) => {
    listeners[kind].push(callback);
    return () => void (listeners[kind] = listeners[kind].filter((entry) => entry !== callback));
  };
  vi.stubGlobal("window", { draggy: { commands: { onBlockStart: on("start"), onOutput: on("output"), onBlockEnd: on("end") } } });
  return (kind: string, event: unknown) => listeners[kind].forEach((listener) => listener(event as never));
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("a command the core runtime runs", () => {
  it("is a running block the shortcut reaches, then a finished one it does not", () => {
    const send = stubEvents();
    const stop = watchCoreCommands();

    send("start", { runId: "run-1", command: "npm test", shell: null, chatId: "chat-1" });
    send("output", { runId: "run-1", chunk: "one\n" });
    expect(agentBlocks().at(-1)).toMatchObject({ output: "one\n", status: "running" });
    send("output", { runId: "run-1", chunk: "two\n" });
    expect(agentBlocks().at(-1)).toEqual({ id: "run-1", command: "npm test", shell: undefined, chatId: "chat-1", output: "one\ntwo\n", status: "running" });
    expect(latestForeground()).toBe("run-1");

    send("end", { runId: "run-1", status: "stopped", exitCode: null, shell: "bash" });
    expect(agentBlocks().at(-1)).toMatchObject({ id: "run-1", status: "stopped", exitCode: null, shell: "bash" });
    expect(latestForeground()).toBeNull();

    stop();
    send("start", { runId: "run-2", command: "ls", shell: "bash", chatId: "chat-1" });
    expect(latestForeground()).toBeNull();
  });
});
