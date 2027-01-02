import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { registerCommandTools } from "../tools/commands";
import { availableTools, resetRegistry, runTool } from "../tools/registry";
import type { ToolContext, ToolEnvironment } from "../tools/registry";
import type { CommandResult, SearchStep } from "../types";
import commandSteps from "../../../shared/fixtures/tools/command-steps.json";

/** The command tool: Code only, in the conversation's own project, reported as it went, and stopped
 * with the turn. */

const CODE: ToolEnvironment = {
  webMode: "on",
  codeExecution: true,
  libraryReady: false,
  hasFolder: true,
  canRunCommands: true,
  commandSandbox: "vm",
  projectRoot: "C:\\projects\\thing",
};

function harness(signal = new AbortController().signal) {
  const steps: SearchStep[] = [];
  const context: ToolContext = {
    t: (key) => key,
    settings: {} as never,
    workspaceId: "project-7",
    chatId: "chat-1",
    pushStep: (step) => steps.push(step),
    patchStep: (id, patch) => {
      const index = steps.findIndex((entry) => entry.id === id);
      if (index !== -1) steps[index] = { ...steps[index], ...patch };
    },
    syncSteps: () => {},
    newId: () => `step-${steps.length}`,
    signal,
    memo: new Map<string, unknown>(),
  };
  return { context, steps };
}

function stubCommands(answer: (command: string, emit: (runId: string, chunk: string) => void) => Promise<CommandResult>) {
  const listeners = new Set<(event: { runId: string; chunk: string }) => void>();
  const emit = (runId: string, chunk: string) => listeners.forEach((listener) => listener({ runId, chunk }));
  const calls: { workspaceId: string; runId: string; command: string; options: unknown }[] = [];
  const cancel = vi.fn(async () => ({ success: true }));

  vi.stubGlobal("window", {
    draggy: {
      commands: {
        run: async (workspaceId: string, runId: string, command: string, options: unknown) => {
          calls.push({ workspaceId, runId, command, options });
          return answer(command, emit);
        },
        cancel,
        onOutput: (callback: (event: { runId: string; chunk: string }) => void) => {
          listeners.add(callback);
          return () => void listeners.delete(callback);
        },
      },
    },
  });

  return { calls, cancel };
}

beforeEach(() => {
  resetRegistry();
  registerCommandTools();
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("where the command tool is offered", () => {
  const names = (environment: ToolEnvironment) => availableTools(environment).map((tool) => tool.name);

  it("is there in a project that can run commands", () => {
    expect(names(CODE)).toContain("run_command");
  });

  it("is not there in a chat, or for a read-only exploration", () => {
    expect(names({ ...CODE, hasFolder: false, canRunCommands: false })).not.toContain("run_command");
    expect(names({ ...CODE, readOnlyTools: true })).not.toContain("run_command");
  });
});

describe("a chat with a folder", () => {
  const names = (environment: ToolEnvironment) => availableTools(environment).map((tool) => tool.name);
  const CHAT: ToolEnvironment = { ...CODE, hasFolder: false, canRunCommands: false, chatFolder: true };

  it("can ask to leave the sandbox, since its commands have no network", () => {
    expect(names(CHAT)).toContain("run_command");
    expect(names(CHAT)).toContain("request_outside_sandbox");
    expect(names(CHAT)).not.toContain("run_as_admin");
  });

  it("gets the task tools with its commands, since a long command moves to a task", () => {
    const tasks = (environment: ToolEnvironment) => names(environment).filter((name) => name.startsWith("task_"));
    expect(tasks(CHAT)).toEqual(["task_output", "task_list", "task_stop", "task_wait", "task_input"]);
    expect(tasks({ ...CHAT, readOnlyTools: true })).toEqual([]);
    expect(tasks({ ...CHAT, chatFolder: false })).toEqual([]);
  });
});

describe("running as administrator", () => {
  const names = (environment: ToolEnvironment) => availableTools(environment).map((tool) => tool.name);

  it("is offered only when YOLO and the system allow it", () => {
    expect(names(CODE)).not.toContain("run_as_admin");
    expect(names({ ...CODE, canElevate: true })).toContain("run_as_admin");
  });

  it("asks the main process for an elevated run", async () => {
    const { calls } = stubCommands(async () => ({ success: true, exitCode: 0, output: "ok" }));
    const { context } = harness();
    await runTool("run_as_admin", { command: "whoami /groups", reason: "needs admin" }, { ...context, permissionMode: "auto" }, { ...CODE, canElevate: true });
    expect(calls[0].options).toMatchObject({ elevated: true, outsideSandbox: true });
  });
});

describe("where a command runs", () => {
  it("in YOLO a command goes to the host, not the VM; in ask mode with a VM available it goes to the VM", async () => {
    const { calls } = stubCommands(async () => ({ success: true, exitCode: 0, output: "" }));
    const { context } = harness();
    await runTool("run_command", { command: "ls" }, { ...context, permissionMode: "auto" }, CODE);
    await runTool("run_command", { command: "ls" }, { ...context, permissionMode: "ask" }, CODE);
    expect(calls[0].options).toMatchObject({ outsideSandbox: true });
    expect(calls[0].options).not.toHaveProperty("sandbox");
    expect(calls[1].options).toMatchObject({ sandbox: true });
    expect(calls[1].options).not.toHaveProperty("outsideSandbox");
  });
});

describe("a sandbox that did not answer", () => {
  it("tells the user it did not answer, in their language, not that it is not set up", async () => {
    const error = "The sandbox did not answer, so the command was not run.";
    stubCommands(async () => ({ success: false, error, sandbox: { state: "failed", error: "wslc.exe did not answer in 90 s" } }));
    const { context, steps } = harness();
    const result = await runTool("run_command", { command: "ls" }, { ...context, permissionMode: "turbo" }, CODE);
    expect(steps.at(-1)?.content).toBe("commandFailed `ls`: sandboxNoAnswerRefused");
    expect(JSON.stringify(result)).toContain(error);
  });
});

describe("the sandbox VM's network on Linux", () => {
  it("stays off unless the setting turns it on", async () => {
    const { calls } = stubCommands(async () => ({ success: true, exitCode: 0, output: "" }));
    const { context } = harness();
    await runTool("run_command", { command: "curl example.com" }, context, CODE);
    await runTool("run_command", { command: "curl example.com" }, { ...context, settings: { sandboxNetwork: true } as never }, CODE);
    expect(calls.map((call) => (call.options as { vmNetwork?: boolean }).vmNetwork)).toEqual([false, true]);
  });
});

describe("running one", () => {
  it("runs in the conversation's workspace and hands the model the output", async () => {
    const { calls } = stubCommands(async () => ({
      success: true,
      exitCode: 0,
      output: "12 passed",
      shell: "pwsh",
    }));
    const { context, steps } = harness();

    const result = await runTool("run_command", { command: "npm test", timeout_seconds: 30 }, context, CODE);

    expect(calls[0]).toMatchObject({
      workspaceId: "project-7",
      command: "npm test",
      options: { timeoutMs: 30_000 },
    });
    expect(result).toContain("Exit code 0.");
    expect(result).toContain("12 passed");
    expect(steps[0]).toMatchObject({ type: "command", isComplete: true, stdout: "12 passed" });
    expect(steps[0].content).toBe("ranCommand `npm test`");
  });

  it("shows output on the step while the command runs, then lets go of the stream", async () => {
    let during = "";
    const { context, steps } = harness();
    const { calls } = stubCommands(async (_command, emit) => {
      emit(`${context.chatId}-step-0`, "building...");
      emit("another-run", "not ours");
      during = String(steps[0].stdout);
      return { success: true, exitCode: 0, output: "done" };
    });

    await runTool("run_command", { command: "npm run build" }, context, CODE);

    expect(calls).toHaveLength(1);
    expect(during).toBe("building...");
    expect(steps[0].stdout).toBe("done");
  });

  it("redraws the transcript while output streams, not once per chunk", async () => {
    const { context } = harness();
    let redraws = 0;
    context.syncSteps = () => void redraws++;
    stubCommands(async (_command, emit) => {
      for (const chunk of ["a\n", "b\n", "c\n"]) emit(`${context.chatId}-step-0`, chunk);
      const before = redraws;
      await new Promise((resolve) => setTimeout(resolve, 200));
      expect(redraws).toBe(before + 1);
      return { success: true, exitCode: 0, output: "a\nb\nc\n" };
    });

    await runTool("run_command", { command: "npm test" }, context, CODE);
  });

  it("says a failed command failed, with its exit code", async () => {
    stubCommands(async () => ({ success: false, exitCode: 1, output: "1 failed" }));
    const { context, steps } = harness();

    const result = await runTool("run_command", { command: "npm test" }, context, CODE);

    expect(result).toContain("Exit code 1.");
    expect(steps[0].content).toBe("commandFailed `npm test` (exit 1)");
  });

  it("stops the command when the turn is stopped", async () => {
    const controller = new AbortController();
    let finish: (result: CommandResult) => void = () => {};
    const { cancel, calls } = stubCommands(
      () => new Promise<CommandResult>((resolve) => (finish = resolve)),
    );
    const { context } = harness(controller.signal);

    const running = runTool("run_command", { command: "npm run dev" }, context, CODE);
    await Promise.resolve();

    controller.abort();
    expect(cancel).toHaveBeenCalledWith(calls[0].runId);

    finish({ success: false, cancelled: true, exitCode: null, output: "" });
    expect(await running).toContain("stopped the command");
  });

  it("reports a command that could not start", async () => {
    stubCommands(async () => ({ success: false, error: "bash is not installed on this computer." }));
    const { context, steps } = harness();

    const result = await runTool("run_command", { command: "ls", shell: "bash" }, context, CODE);

    expect(result).toContain("bash is not installed");
    expect(steps[0].type).toBe("error");
  });
});

/** A command's step and result as `shared/fixtures/tools/command-steps.json` pins them; app/src-tauri/src/agent/commands.rs
 * runs the same cases through the Rust command tools. */
export async function driveCommand(input: {
  tool: string;
  args: Record<string, unknown>;
  place: string;
  mode: string;
  chunks?: string[];
  reply: unknown;
}) {
  const { context, steps } = harness();
  let running: Record<string, unknown> | undefined;
  const { calls } = stubCommands(async (_command, emit) => {
    if (input.chunks) {
      for (const chunk of input.chunks) emit(calls[calls.length - 1].runId, chunk);
      running = { ...shape(steps[0]), ...(steps[0].runId ? { runId: true } : {}) };
    }
    return input.reply as CommandResult;
  });
  const environment = { ...CODE, commandSandbox: input.place as ToolEnvironment["commandSandbox"], canElevate: input.tool === "run_as_admin" };
  const text = await runTool(input.tool, input.args, { ...context, permissionMode: input.mode as never, environment }, environment);
  const limit = input.args.timeout_seconds !== undefined ? { timeoutMs: (calls[0].options as { timeoutMs: number }).timeoutMs } : {};
  return { ...(running ? { running } : {}), steps: steps.map(shape), text: String(text), ...limit };
}

function shape(step: SearchStep) {
  return {
    type: step.type,
    content: step.content,
    isComplete: step.isComplete,
    ...(step.failed ? { failed: true } : {}),
    ...(step.stdout !== undefined ? { stdout: step.stdout } : {}),
    ...(step.taskId ? { taskId: step.taskId } : {}),
    ...(step.commandFiles ? { commandFiles: step.commandFiles } : {}),
    ...(step.adminReason !== undefined ? { adminReason: step.adminReason } : {}),
  };
}

describe("command steps shared with the Rust tools", () => {
  it.each(commandSteps.cases.map((entry) => [entry.name, entry] as const))("%s", async (_name, entry) => {
    expect(await driveCommand(entry.input)).toEqual(entry.expected);
  });
});
