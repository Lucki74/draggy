import { registerTools, toolFailed, toolOk } from "./registry";
import type { CommandSandbox, ToolOutcome } from "./registry";
import { canRunCommands, registerTaskTools } from "./tasks";
import type { ToolSpec } from "./registry";
import { SHELL_IDS } from "../terminal/shells";
import { markForeground, unmarkForeground } from "../tasks/taskStore";
import { appendAgentBlock, finishAgentBlock, startAgentBlock } from "../terminal/terminalBus";
import { publishGitNotice, recheckSandbox, refreshSandbox } from "../app/sandbox";

/** Commands in the project folder, the way a developer uses a terminal: git, gh, package managers,
 * tests and builds. Every call goes through the permission engine as a command. */

const MAX_TIMEOUT_SECONDS = 600;
/** How much of a running command's output the step holds before it ends. */
const LIVE_OUTPUT_CHARS = 20000;

const runCommand: ToolSpec = {
  name: "run_command",
  group: "shell",
  description:
    "Run a command in the project folder, the way a developer types it in a terminal: git, gh, npm, pnpm, cargo, python, tests, builds and linters. The system prompt says where commands run. Returns what it printed and its exit code. The folder and environment variables it ends with carry over to the next command. A command that outlasts its time limit keeps running as a background task instead of being stopped. Pass flags that avoid prompts.",
  parameters: {
    command: { type: "string", description: "The command line to run, as it would be typed." },
    shell: {
      type: "string",
      description:
        'Optional. One of "pwsh", "powershell", "cmd", "bash", "sh" or "zsh". Leave it out to use this computer\'s default shell. On Windows, bash passes /F-style flags through as written, so write `taskkill /F`, not `taskkill //F`.',
    },
    timeout_seconds: {
      type: "integer",
      description:
        "Optional. How long it may run before it moves to the background, up to 600. Defaults to 120.",
    },
    background: {
      type: "boolean",
      description:
        "Optional. Set true for something that keeps running, like a dev server or a watcher, or that takes long: it starts at once and you read it with task_output.",
    },
  },
  required: ["command"],
  usage: '{"command": "npm test"} → runs the tests in the project and returns what they printed',
  annotations: {
    executes: true,
    readOnly: false,
    readOnlyHint: false,
    destructive: true,
    destructiveHint: true,
    idempotent: false,
    idempotentHint: false,
    openWorld: true,
    openWorldHint: true,
  },
  available: canRunCommands,
  run: (args, ctx) => runInBox(args, ctx, false),
};

const requestOutsideSandbox: ToolSpec = {
  name: "request_outside_sandbox",
  group: "shell",
  description:
    "Ask the user to let one command run directly on this computer, with access to the whole computer and the network. Use this only when run_command failed for lack of access, or the command needs the network, a folder outside the project or the rest of the computer. The user is asked first.",
  parameters: {
    command: { type: "string", description: "The command line to run, as it would be typed." },
    reason: { type: "string", description: "One line telling the user why run_command is not enough." },
    shell: runCommand.parameters.shell,
    timeout_seconds: runCommand.parameters.timeout_seconds,
    background: runCommand.parameters.background,
  },
  required: ["command", "reason"],
  usage: '{"command": "npm install", "reason": "needs the network"} → asks, then runs it on this computer',
  annotations: { ...runCommand.annotations, outsideSandbox: true },
  // Only a ready sandbox, or a place not read yet, has an outside to ask for. Elsewhere run_command asks for each command.
  available: (environment) =>
    canRunCommands(environment) && (environment.commandSandbox === "vm" || environment.commandSandbox === undefined),
  run: (args, ctx) => runInBox(args, ctx, true),
};

const runAsAdmin: ToolSpec = {
  name: "run_as_admin",
  group: "shell",
  description:
    "Run one command as administrator, for something that needs it, like installing a service or editing a protected setting. The user reads the whole command first and can decline, and then the system asks. So keep it short: at most 10 lines of 75 characters, and a longer line counts as several. On Windows it runs in cmd: one line, with & between steps. On macOS and Linux it runs in sh as root: files it makes belong to root, and PATH has only the system's own folders. It counts as running there until everything it started has ended, so leave nothing in the background. Use run_command for everything else.",
  parameters: {
    command: { type: "string", description: "The command line to run, as it would be typed in cmd on Windows or in sh elsewhere." },
    reason: { type: "string", description: "One line telling the user why administrator rights are needed." },
    timeout_seconds: {
      type: "integer",
      description:
        "Optional. How long it may run, up to 600. Defaults to 120. It never moves to the background: on macOS and Linux it is ended then, and on Windows it may run on unseen. Ask for 600 for an install, since one that is cut off can leave things broken.",
    },
  },
  required: ["command", "reason"],
  usage: '{"command": "sc query spooler", "reason": "reads a protected service"} → the user agrees, then it runs as administrator',
  annotations: { ...runCommand.annotations, outsideSandbox: true },
  available: (environment) => canRunCommands(environment) && Boolean(environment.hasFolder && environment.canElevate),
  run: (args, ctx) => runInBox({ ...args, background: false }, ctx, true, true),
};

async function runInBox(
  args: Record<string, unknown>,
  ctx: Parameters<ToolSpec["run"]>[1],
  outside: boolean,
  elevated = false,
): Promise<string | ToolOutcome> {
  {
    const command = String(args.command).trim();
    const shell = (SHELL_IDS as readonly string[]).includes(String(args.shell)) ? String(args.shell) : undefined;
    const seconds = Math.min(Math.max(Number(args.timeout_seconds) || 120, 1), MAX_TIMEOUT_SECONDS);
    const background = args.background === true;
    const stepId = ctx.newId();
    const api = window.draggy?.commands;
    const place = sandboxOptions(ctx.permissionMode, ctx.environment?.commandSandbox, outside);
    const sandboxed = "sandbox" in place;
    recheckSandbox();

    ctx.pushStep({
      id: stepId,
      type: "command",
      content: `${ctx.t("runningCommand")} \`${command}\``,
      isComplete: false,
      fileContent: command,
      language: shell,
      runId: `${ctx.chatId ?? "turn"}-${stepId}`,
      ...(elevated ? { adminReason: String(args.reason ?? "").trim() } : {}),
    });

    if (!api || !ctx.workspaceId) {
      ctx.patchStep(stepId, { isComplete: true, type: "error" });
      ctx.syncSteps();
      return "TOOL RESULT (run_command): Commands cannot run here.";
    }

    // Stopping the turn stops the command, and whatever it started.
    const runId = `${ctx.chatId ?? "turn"}-${stepId}`;
    const stop = () => void api.cancel(runId);
    ctx.signal.addEventListener("abort", stop, { once: true });
    startAgentBlock({ id: runId, command, shell, chatId: ctx.chatId });
    markForeground(runId);

    // The pane shows output as it arrives; the step keeps the whole of it when the command ends.
    let live = "";
    let redraw: ReturnType<typeof setTimeout> | undefined;
    const unsubscribe = api.onOutput?.((event) => {
      if (event.runId !== runId) return;
      live = (live + event.chunk).slice(-LIVE_OUTPUT_CHARS);
      appendAgentBlock(runId, event.chunk);
      ctx.patchStep(stepId, { stdout: live });
      // The transcript redraws a few times a second, not on every chunk.
      redraw ??= setTimeout(() => {
        redraw = undefined;
        ctx.syncSteps();
      }, 150);
    });

    const result = await api
      .run(ctx.workspaceId, runId, command, {
        shell,
        timeoutMs: seconds * 1000,
        chatId: ctx.chatId,
        background,
        ...place,
        ...(elevated ? { elevated: true } : {}),
        chatFolder: Boolean(ctx.environment?.chatFolder),
        vmNetwork: ctx.settings?.sandboxNetwork === true,
      })
      .finally(() => {
        ctx.signal.removeEventListener("abort", stop);
        unmarkForeground(runId);
        unsubscribe?.();
        clearTimeout(redraw);
      });

    publishGitNotice(ctx.workspaceId, result.gitNotice);
    // The notice takes up what the refusal found.
    if (result.sandbox) void refreshSandbox();
    if (result.error && result.exitCode === undefined) {
      finishAgentBlock(runId, { status: "failed" });
      const why = result.sandbox?.state === "failed" ? ctx.t("sandboxNoAnswerRefused") : result.error;
      ctx.patchStep(stepId, {
        isComplete: true,
        type: "error",
        content: `${ctx.t("commandFailed")} \`${command}\`: ${why}`,
      });
      ctx.syncSteps();
      return toolFailed(`TOOL RESULT (run_command): Could not run the command. ${result.error}`);
    }

    if (result.background || result.detached) {
      const taskId = result.taskId ?? "";
      finishAgentBlock(runId, { status: "background", shell: result.shell ?? shell });
      ctx.patchStep(stepId, {
        isComplete: true,
        content: `${ctx.t("commandBackground")} \`${command}\``,
        stdout: result.output ?? "",
        language: result.shell ?? shell,
        taskId,
      });
      ctx.syncSteps();
      const why = result.left
        ? "The command ended, but a program it started is still running."
        : `The command is still running: it passed its ${seconds} second limit or the user sent it away.`;
      const first = result.detached
        ? `${why} It keeps running as background task ${taskId}.`
        : `Started in the background as task ${taskId}.`;
      const hint = !sandboxed || result.left
        ? ""
        : " If it should have finished by now, it may be stuck in the sandbox: run it once with request_outside_sandbox rather than trying variants.";
      const seen = result.output ? `\n\nOutput so far:\n${result.output}` : "";
      return `TOOL RESULT (run_command): ${first} Read it with task_output, wait for it with task_wait, end it with task_stop. You are told when it ends.${result.detached ? hint : ""}${seen}`;
    }

    const output = result.output ?? "";
    const verb = result.cancelled
      ? ctx.t("commandStopped")
      : result.timedOut
        ? ctx.t("commandTimedOut")
        : result.success
          ? ctx.t("ranCommand")
          : ctx.t("commandFailed");

    finishAgentBlock(runId, {
      status: result.cancelled || result.timedOut ? "stopped" : result.success ? "done" : "failed",
      exitCode: result.exitCode ?? null,
      shell: result.shell ?? shell,
    });
    ctx.patchStep(stepId, {
      isComplete: true,
      content: `${verb} \`${command}\`${result.success || result.cancelled ? "" : ` (exit ${result.exitCode ?? "?"})`}`,
      ...(result.success || result.cancelled ? {} : { failed: true }),
      stdout: output,
      language: result.shell ?? shell,
      ...(result.success && result.files ? { commandFiles: result.files } : {}),
    });
    ctx.syncSteps();

    if (result.cancelled) return "TOOL RESULT (run_command): The user stopped the command.";

    const status = result.timedOut
      ? `The command was still running after ${seconds} seconds ${result.left ? "and cannot be ended from here, so it may still be running as administrator." : "and was stopped."}${sandboxed ? " If it hung in the sandbox, run it once with request_outside_sandbox rather than trying variants." : ""}`
      : `Exit code ${result.exitCode}.`;
    const outsideNote = result.outside
      ? `\nIt ended in ${result.outside}, outside the project, so the next command starts in the project folder.`
      : "";
    const shellNote = result.notice ? `
${result.notice}` : "";

    const text = `TOOL RESULT (run_command): ${status}${result.truncated ? " The middle of the output was cut." : ""}${shellNote}${outsideNote}\n\n${output || "(no output)"}`;
    return result.success && !result.timedOut ? toolOk(text) : toolFailed(text);
  }
}

/** YOLO and an approved request run outside the sandbox; every other mode runs in it. */
export function sandboxOptions(mode: string | undefined, where: CommandSandbox | undefined, outside: boolean) {
  // Only a turn with no answer yet about the sandbox falls back to Auto mode's old place, this computer.
  if (outside || where === "host" || where === "mac" || (where === undefined && mode === "auto")) return { outsideSandbox: true as const };
  return { sandbox: true as const };
}

export function registerCommandTools(): void {
  registerTools([runCommand, requestOutsideSandbox, runAsAdmin]);
  registerTaskTools();
}
