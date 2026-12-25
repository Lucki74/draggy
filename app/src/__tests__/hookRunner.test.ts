// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { createHookRunner, hookNoticeText } from "../agent/hookRunner";
import type { HookEntry } from "../agent/hooks";
import { translations } from "../translations";

type RunResult = { success: boolean; exitCode?: number | null; stdout?: string; stderr?: string; timedOut?: boolean; error?: string };

const entry = (event: HookEntry["event"], command: string, matcher = ""): HookEntry => ({ event, matcher, command, timeout: 30, enabled: true });

function mockRun(results: RunResult[]) {
  const run = vi.fn(async (..._args: unknown[]) => results.shift() ?? { success: true, exitCode: 0, stdout: "", stderr: "" });
  (window as unknown as { draggy: unknown }).draggy = { hooks: { run } };
  return run;
}

const notify = vi.fn((..._args: unknown[]) => true);

const base = { workspaceId: "/p", chatId: "c1", cwd: "/p", permissionMode: "ask" };

afterEach(() => {
  notify.mockClear();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("hook runner", () => {
  it("denies in every mode and sends no sandbox option, so the hook runs on the host", async () => {
    for (const permissionMode of ["plan", "ask", "acceptEdits", "turbo", "auto"]) {
      const run = mockRun([{ success: false, exitCode: 2, stderr: "no writes" }]);
      const runner = createHookRunner({ ...base, permissionMode, entries: [entry("PreToolUse", "a")] });
      expect(await runner.runHooks("PreToolUse", "write_file", {})).toEqual({ action: "deny", message: "no writes" });
      expect(Object.keys(run.mock.calls[0][3] as object).sort()).toEqual(["chatFolder", "chatId", "payload", "timeoutMs"]);
    }
  });

  it("denies a tool call when a hook exits 2 and skips later hooks", async () => {
    const run = mockRun([{ success: false, exitCode: 2, stderr: "no writes" }]);
    const runner = createHookRunner({ ...base, entries: [entry("PreToolUse", "a", "write_file"), entry("PreToolUse", "b")] });
    const decision = await runner.runHooks("PreToolUse", "write_file", { path: "x" });
    expect(decision).toEqual({ action: "deny", message: "no writes" });
    expect(run).toHaveBeenCalledTimes(1);
    const options = run.mock.calls[0][3] as { payload: string; timeoutMs: number; chatFolder: boolean };
    expect(JSON.parse(options.payload).hook_event_name).toBe("PreToolUse");
    expect(options.timeoutMs).toBe(30000);
    expect(options.chatFolder).toBe(false);
  });

  it("skips hooks whose matcher does not fit the tool", async () => {
    const run = mockRun([]);
    const runner = createHookRunner({ ...base, entries: [entry("PreToolUse", "a", "edit_file")] });
    expect(await runner.runHooks("PreToolUse", "write_file", {})).toEqual({ action: "continue" });
    expect(run).not.toHaveBeenCalled();
  });

  it("blocks a tool call whose hook cannot start and tells the chat once per hook per chat", async () => {
    mockRun([{ success: false, error: "no way" }, { success: false, error: "no way" }]);
    const runner = createHookRunner({ ...base, chatId: "once", entries: [entry("PreToolUse", "check.sh")], onNotice: notify });
    const blocked = { action: "deny", message: 'This call was blocked because the hook "check.sh" could not start: no way. Tell the user; it stays blocked until they fix or turn off the hook.' };
    expect(await runner.runHooks("PreToolUse", "write_file", {})).toEqual(blocked);
    expect(await runner.runHooks("PreToolUse", "write_file", {})).toEqual(blocked);
    expect(notify).toHaveBeenCalledTimes(1);
    expect(notify).toHaveBeenCalledWith({ kind: "unanswered", event: "PreToolUse", command: "check.sh", cause: "cannotStart", message: "no way", seconds: 30, project: false });
    notify.mockClear();
    mockRun([{ success: false, error: "no way" }]);
    const elsewhere = createHookRunner({ ...base, chatId: "once-shell-2", entries: [entry("PreToolUse", "check.sh")], onNotice: notify });
    await elsewhere.runHooks("PreToolUse", "write_file", {});
    expect(notify).toHaveBeenCalledTimes(1);
  });

  it("shows the notice again when the chat dropped it", async () => {
    mockRun([{ success: false, error: "no way" }, { success: false, error: "no way" }, { success: false, error: "no way" }]);
    const dropOnce = vi.fn().mockReturnValueOnce(false).mockReturnValue(true);
    const runner = createHookRunner({ ...base, chatId: "dropped", entries: [entry("PreToolUse", "check.sh")], onNotice: dropOnce });
    for (let i = 0; i < 3; i++) await runner.runHooks("PreToolUse", "write_file", {});
    expect(dropOnce).toHaveBeenCalledTimes(2);
  });

  it("blocks a tool call whose hook timed out or was killed, and tells the chat once per hook", async () => {
    const timedOut = { success: false, exitCode: null, stdout: "", stderr: "", timedOut: true };
    const killed = { success: false, exitCode: null, stdout: "", stderr: "", timedOut: false };
    mockRun([timedOut, timedOut, killed]);
    const runner = createHookRunner({ ...base, chatId: "started", entries: [entry("PreToolUse", "slow.sh"), entry("PreToolUse", "oom.sh", "edit_file")], onNotice: notify });
    const late = 'This call was blocked because the hook "slow.sh" timed out after 30 s. Tell the user; it stays blocked until they fix or turn off the hook.';
    expect(await runner.runHooks("PreToolUse", "write_file", {})).toEqual({ action: "deny", message: late });
    expect(await runner.runHooks("PreToolUse", "write_file", {})).toEqual({ action: "deny", message: late });
    mockRun([{ success: true, exitCode: 0 }, killed]);
    expect(await runner.runHooks("PreToolUse", "edit_file", {})).toEqual({
      action: "deny",
      message: 'This call was blocked because the hook "oom.sh" was stopped before it finished. Tell the user; it stays blocked until they fix or turn off the hook.',
    });
    expect(notify.mock.calls.map(([notice]) => (notice as { cause: string }).cause)).toEqual(["timedOut", "killed"]);
  });

  it("treats a hook ended by stopping the chat as a cancel, not a block", async () => {
    let finish: (value: RunResult) => void = () => {};
    const run = vi.fn((..._args: unknown[]) => new Promise<RunResult>((resolve) => (finish = resolve)));
    (window as unknown as { draggy: unknown }).draggy = { hooks: { run, cancel: vi.fn(async () => ({ cancelled: true })) } };
    const controller = new AbortController();
    const runner = createHookRunner({ ...base, chatId: "cancelled", entries: [entry("PreToolUse", "slow.sh")], onNotice: notify, signal: controller.signal });
    const pending = runner.runHooks("PreToolUse", "write_file", {});
    await vi.waitFor(() => expect(run).toHaveBeenCalled());
    controller.abort();
    finish({ success: false, exitCode: null, stdout: "", stderr: "", timedOut: false });
    expect(await pending).toEqual({ action: "continue" });
    expect(notify).not.toHaveBeenCalled();
  });

  it("blocks every tool call when a trusted project's hooks file cannot be read, and tells the chat once", async () => {
    const run = mockRun([]);
    const loadProject = async () => ({ entries: [], untrusted: false, unreadable: "Unexpected end of JSON input" });
    const runner = createHookRunner({ ...base, chatId: "unreadable", entries: [entry("PreToolUse", "user.sh", "edit_file")], loadProject, onNotice: notify });
    const blocked = {
      action: "deny",
      message: "This call was blocked because the project's hooks file .draggy/hooks.json cannot be read: Unexpected end of JSON input. Tell the user; it stays blocked until they fix or remove the file.",
    };
    expect(await runner.runHooks("PreToolUse", "write_file", {})).toEqual(blocked);
    expect(await runner.runHooks("PreToolUse", "read_file", {})).toEqual(blocked);
    expect(await runner.runHooks("PostToolUse", "read_file", {}, "ok")).toEqual({ action: "continue" });
    expect(await runner.runLifecycleHook("Stop", false)).toEqual({ action: "continue" });
    expect(run).not.toHaveBeenCalled();
    expect(notify).toHaveBeenCalledTimes(1);
    expect(notify).toHaveBeenCalledWith({ kind: "unreadable", message: "Unexpected end of JSON input" });
  });

  it("lets the call through once the broken hook is turned off in settings", async () => {
    const run = mockRun([{ success: false, error: "no way" }]);
    const runner = createHookRunner({ ...base, entries: [{ ...entry("PreToolUse", "check.sh"), enabled: false }] });
    expect(await runner.runHooks("PreToolUse", "write_file", {})).toEqual({ action: "continue" });
    expect(run).not.toHaveBeenCalled();
  });

  it("blocks when the bridge call itself throws", async () => {
    const run = vi.fn(async () => {
      throw new Error("bridge gone");
    });
    (window as unknown as { draggy: unknown }).draggy = { hooks: { run } };
    const runner = createHookRunner({ ...base, chatId: "throws", entries: [entry("PreToolUse", "check.sh")] });
    expect(await runner.runHooks("PreToolUse", "write_file", {})).toMatchObject({ action: "deny" });
  });

  it("names a project hook's file in its notice", async () => {
    mockRun([{ success: false, error: "gone" }]);
    const runner = createHookRunner({ ...base, chatId: "project", entries: [], loadProject: async () => ({ entries: [entry("PreToolUse", "lint.sh")], untrusted: false }), onNotice: notify });
    await runner.runHooks("PreToolUse", "write_file", {});
    expect(notify).toHaveBeenCalledWith(expect.objectContaining({ kind: "unanswered", project: true }));
  });

  it("never blocks on a Stop, PostToolUse or SessionStart hook that cannot start or times out, and still tells the chat", async () => {
    mockRun([{ success: false, error: "no sh" }, { success: false, error: "no sh" }, { success: false, exitCode: null, timedOut: true }]);
    const runner = createHookRunner({ ...base, chatId: "after", entries: [entry("PostToolUse", "log.sh"), entry("SessionStart", "ctx.sh"), entry("Stop", "tests.sh")], onNotice: notify });
    expect(await runner.runHooks("PostToolUse", "write_file", {}, "ok")).toEqual({ action: "error", message: "log.sh: no sh" });
    expect(await runner.runLifecycleHook("SessionStart", false)).toEqual({ action: "error", message: "ctx.sh: no sh" });
    expect(await runner.runLifecycleHook("Stop", false)).toEqual({ action: "error", message: "tests.sh: hook timed out" });
    expect(notify).toHaveBeenCalledTimes(3);
  });

  it("lets the call go on when a hook started and exited with an error", async () => {
    mockRun([{ success: false, exitCode: 1, stderr: "crashed" }]);
    const runner = createHookRunner({ ...base, entries: [entry("PreToolUse", "a")], onNotice: notify });
    expect(await runner.runHooks("PreToolUse", "write_file", {})).toEqual({ action: "error", message: "a: hook exited with 1" });
    expect(notify).toHaveBeenCalledWith({ kind: "error", event: "PreToolUse", message: "a: hook exited with 1" });
  });

  it("writes each notice with the cause and the place to fix it", () => {
    const t = (key: string) => (translations.en as Record<string, string>)[key] ?? key;
    const notice = { kind: "unanswered", event: "PreToolUse", command: "./g.sh", cause: "cannotStart", message: "./g.sh: 3: jq: not found", seconds: 60, project: false } as const;
    expect(hookNoticeText(notice, t)).toBe('The hook "./g.sh" cannot start: ./g.sh: 3: jq: not found. Fix it or turn it off in Settings > Code > Hooks.');
    expect(hookNoticeText({ ...notice, message: "sh is not installed on this computer.", project: true }, t)).toBe(
      'The hook "./g.sh" cannot start: sh is not installed on this computer. Fix it or turn it off in the project\'s .draggy/hooks.json.',
    );
    expect(hookNoticeText({ ...notice, cause: "timedOut" }, t)).toBe('The hook "./g.sh" timed out after 60 s. Fix it or turn it off in Settings > Code > Hooks.');
    expect(hookNoticeText({ ...notice, cause: "killed" }, t)).toBe('The hook "./g.sh" was stopped before it finished. Fix it or turn it off in Settings > Code > Hooks.');
    expect(hookNoticeText({ kind: "unreadable", message: "the file is not a JSON object" }, t)).toBe(
      "The project's hooks file .draggy/hooks.json cannot be read: the file is not a JSON object. Tool calls in this project stay blocked until you fix the file in an editor or remove it.",
    );
  });

  it("joins SessionStart output as context", async () => {
    mockRun([{ success: true, exitCode: 0, stdout: "branch main" }]);
    const runner = createHookRunner({ ...base, entries: [entry("SessionStart", "a")] });
    expect(await runner.runLifecycleHook("SessionStart", false)).toEqual({ action: "continue", context: "branch main" });
  });

  it("runs SessionStart once for a turn that is tried again", async () => {
    const run = mockRun([{ success: true, exitCode: 0, stdout: "branch main" }]);
    const runner = createHookRunner({ ...base, entries: [entry("SessionStart", "a")] });
    const first = await runner.runLifecycleHook("SessionStart", false);
    expect(await runner.runLifecycleHook("SessionStart", false)).toEqual(first);
    expect(run).toHaveBeenCalledTimes(1);
  });

  it("passes stop_hook_active on a Stop repeat", async () => {
    const run = mockRun([{ success: false, exitCode: 2, stderr: "tests fail" }]);
    const runner = createHookRunner({ ...base, entries: [entry("Stop", "a")] });
    expect(await runner.runLifecycleHook("Stop", true)).toEqual({ action: "deny", message: "tests fail" });
    const payload = JSON.parse((run.mock.calls[0][3] as { payload: string }).payload);
    expect(payload.stop_hook_active).toBe(true);
  });

  it("reports a timed out hook as an error", async () => {
    mockRun([{ success: false, timedOut: true, exitCode: null }]);
    const runner = createHookRunner({ ...base, entries: [entry("Stop", "a")] });
    expect(await runner.runLifecycleHook("Stop", false)).toEqual({ action: "error", message: "a: hook timed out" });
  });

  it("tells the chat once when project hooks are untrusted", async () => {
    const runner = createHookRunner({
      ...base,
      entries: [],
      loadProject: async () => ({ entries: [], untrusted: true }),
      onNotice: notify,
    });
    await runner.runHooks("PreToolUse", "write_file", {});
    await runner.runHooks("PostToolUse", "write_file", {}, "ok");
    expect(notify).toHaveBeenCalledTimes(1);
    expect(notify).toHaveBeenCalledWith({ kind: "untrusted" });
  });


  it("runs no project hook that the loader did not return", async () => {
    const run = mockRun([]);
    const runner = createHookRunner({ ...base, entries: [], loadProject: async () => ({ entries: [], untrusted: true }) });
    expect(await runner.runHooks("PreToolUse", "write_file", {})).toEqual({ action: "continue" });
    expect(run).not.toHaveBeenCalled();
  });

  it("lets the tool run when loading project hooks throws", async () => {
    const run = mockRun([]);
    const runner = createHookRunner({
      ...base,
      entries: [],
      loadProject: async () => {
        throw new Error("bad digest");
      },
      onNotice: notify,
    });
    const decision = await runner.runHooks("PreToolUse", "write_file", { path: "x" });
    expect(decision).toEqual({ action: "continue" });
    expect(run).not.toHaveBeenCalled();
    expect(notify).toHaveBeenCalledWith({ kind: "error", event: "SessionStart", message: "bad digest" });
  });

  it("cancels the running hook by its run id when the chat is stopped", async () => {
    let finish: (value: RunResult) => void = () => {};
    const run = vi.fn((..._args: unknown[]) => new Promise<RunResult>((resolve) => (finish = resolve)));
    const cancel = vi.fn(async () => ({ cancelled: true }));
    (window as unknown as { draggy: unknown }).draggy = { hooks: { run, cancel } };
    const controller = new AbortController();
    const runner = createHookRunner({ ...base, entries: [entry("Stop", "sleep 600")], signal: controller.signal });
    const pending = runner.runLifecycleHook("Stop", false);
    await vi.waitFor(() => expect(run).toHaveBeenCalled());
    controller.abort();
    expect(cancel).toHaveBeenCalledWith(run.mock.calls[0][1]);
    finish({ success: true, exitCode: 0 });
    expect(await pending).toEqual({ action: "continue" });
  });

  it("runs a subagent's hooks in the chat's folder, tells them the child's worktree, and stops them with the child", async () => {
    let finish: (value: RunResult) => void = () => {};
    const run = vi.fn((..._args: unknown[]) => new Promise<RunResult>((resolve) => (finish = resolve)));
    const cancel = vi.fn(async () => ({ cancelled: true }));
    (window as unknown as { draggy: unknown }).draggy = { hooks: { run, cancel } };
    const child = new AbortController();
    const runner = createHookRunner({ ...base, entries: [entry("PreToolUse", "check.sh")], signal: new AbortController().signal });
    const pending = runner.runHooks("PreToolUse", "write_file", {}, undefined, { cwd: "/p/.draggy/worktrees/t1", signal: child.signal });
    await vi.waitFor(() => expect(run).toHaveBeenCalled());
    expect(run.mock.calls[0][0]).toBe("/p");
    expect(JSON.parse((run.mock.calls[0][3] as { payload: string }).payload)).toMatchObject({ session_id: "c1", cwd: "/p/.draggy/worktrees/t1" });
    child.abort();
    expect(cancel).toHaveBeenCalledWith(run.mock.calls[0][1]);
    finish({ success: false, exitCode: null });
    expect(await pending).toEqual({ action: "continue" });
  });

  it("sends the stop again until the host has the run, since a large run's arguments reach it after the stop", async () => {
    vi.useFakeTimers();
    let finish: (value: RunResult) => void = () => {};
    const run = vi.fn((..._args: unknown[]) => new Promise<RunResult>((resolve) => (finish = resolve)));
    const answers = [false, false, true];
    const cancel = vi.fn(async () => ({ cancelled: answers.shift() ?? true }));
    (window as unknown as { draggy: unknown }).draggy = { hooks: { run, cancel } };
    const controller = new AbortController();
    const runner = createHookRunner({ ...base, entries: [entry("PreToolUse", "slow.sh")], onNotice: notify, signal: controller.signal });
    const pending = runner.runHooks("PreToolUse", "write_file", {});
    await vi.waitFor(() => expect(run).toHaveBeenCalled());
    controller.abort();
    await vi.advanceTimersByTimeAsync(500);
    expect(cancel).toHaveBeenCalledTimes(3);
    expect(cancel.mock.calls.every((call: unknown[]) => call[0] === run.mock.calls[0][1])).toBe(true);
    finish({ success: false, exitCode: null, stdout: "", stderr: "", timedOut: false });
    expect(await pending).toEqual({ action: "continue" });
    vi.useRealTimers();
  });

  it("stops sending the stop once the run has answered", async () => {
    vi.useFakeTimers();
    let finish: (value: RunResult) => void = () => {};
    const run = vi.fn((..._args: unknown[]) => new Promise<RunResult>((resolve) => (finish = resolve)));
    const cancel = vi.fn(async () => ({ cancelled: false }));
    (window as unknown as { draggy: unknown }).draggy = { hooks: { run, cancel } };
    const controller = new AbortController();
    const runner = createHookRunner({ ...base, entries: [entry("PreToolUse", "slow.sh")], onNotice: notify, signal: controller.signal });
    const pending = runner.runHooks("PreToolUse", "write_file", {});
    await vi.waitFor(() => expect(run).toHaveBeenCalled());
    controller.abort();
    await vi.advanceTimersByTimeAsync(120);
    finish({ success: true, exitCode: 0 });
    expect(await pending).toEqual({ action: "continue" });
    const sent = cancel.mock.calls.length;
    await vi.advanceTimersByTimeAsync(500);
    expect(cancel).toHaveBeenCalledTimes(sent);
    vi.useRealTimers();
  });

  it("sends no stop when the chat is not stopped", async () => {
    const run = vi.fn(async (..._args: unknown[]) => ({ success: true, exitCode: 0, stdout: "", stderr: "" }));
    const cancel = vi.fn(async () => ({ cancelled: false }));
    (window as unknown as { draggy: unknown }).draggy = { hooks: { run, cancel } };
    const controller = new AbortController();
    const runner = createHookRunner({ ...base, entries: [entry("PreToolUse", "ok.sh")], signal: controller.signal });
    expect(await runner.runHooks("PreToolUse", "write_file", {})).toEqual({ action: "continue" });
    expect(cancel).not.toHaveBeenCalled();
  });

  it("starts no Stop hook once the chat is stopped", async () => {
    const run = mockRun([]);
    const controller = new AbortController();
    controller.abort();
    const runner = createHookRunner({ ...base, entries: [entry("Stop", "x")], signal: controller.signal });
    expect(await runner.runLifecycleHook("Stop", false)).toEqual({ action: "continue" });
    expect(run).not.toHaveBeenCalled();
  });

  it("skips tool hooks for a call with no readable name", async () => {
    const run = mockRun([]);
    const runner = createHookRunner({ ...base, entries: [entry("PreToolUse", "x")] });
    expect(await runner.runHooks("PreToolUse", "", {})).toEqual({ action: "continue" });
    expect(run).not.toHaveBeenCalled();
  });
});
