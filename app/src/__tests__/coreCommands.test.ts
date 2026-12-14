import { afterEach, describe, expect, it, vi } from "vitest";
import { watchCoreCommands } from "../agent/coreCommands";
import { agentBlocks } from "../terminal/terminalBus";

/** Under "core" the command tool runs in Rust: its events feed the terminal pane as `runInBox` feeds it under
 * "web". */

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
  it("is a running block, then a finished one", () => {
    const send = stubEvents();
    const stop = watchCoreCommands();

    send("start", { runId: "run-1", command: "npm test", shell: null });
    send("output", { runId: "run-1", chunk: "one\n" });
    send("output", { runId: "run-1", chunk: "two\n" });
    expect(agentBlocks().at(-1)).toEqual({ id: "run-1", command: "npm test", shell: undefined, output: "one\ntwo\n", status: "running" });

    send("end", { runId: "run-1", status: "stopped", exitCode: null, shell: "bash" });
    expect(agentBlocks().at(-1)).toMatchObject({ id: "run-1", status: "stopped", exitCode: null, shell: "bash" });

    stop();
    send("start", { runId: "run-2", command: "ls", shell: "bash" });
    expect(agentBlocks().at(-1)?.id).toBe("run-1");
  });
});
