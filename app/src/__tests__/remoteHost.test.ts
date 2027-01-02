// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createRemoteHost, projectMessage, type HostDeps } from "../remote/host";
import type { RemoteModelGroup } from "../remote/protocol";
import { defaultSettings } from "../app/settings";
import type { ChatSession, Message, RemoteCall, Workspace } from "../types";

const chatSpace = { id: "default", name: "", kind: "default", rootPath: null, permissionMode: "auto", settings: {}, grants: [] };
const project = { id: "p1", name: "weather-cli", kind: "project", rootPath: "C:/weather-cli", permissionMode: "ask", settings: {}, grants: [] };

function message(patch: Partial<Message>): Message {
  return { id: "m1", role: "assistant", content: "Hello", ...patch } as Message;
}

function setup(sessions: ChatSession[] = [], settings = {}) {
  const replies: { deviceId: string; id: number; value?: unknown; error?: string }[] = [];
  const pushes: { deviceId: string; name: string; value: unknown }[] = [];
  const git = {
    status: vi.fn(async () => ({
      available: true,
      isRepo: true,
      files: [
        { path: "src/a.ts", kind: "modified", staged: false, unstaged: true },
        { path: "src/b.ts", kind: "modified", staged: true, unstaged: false },
      ],
    })),
    diff: vi.fn(async () => ({ success: true, diff: "+1" })),
    stage: vi.fn(async () => ({ success: true })),
    unstage: vi.fn(async () => ({ success: true })),
    commit: vi.fn(async () => ({ success: true })),
  };
  const shell = { open: vi.fn(async () => ({ success: true, id: "t1" })), write: vi.fn(), close: vi.fn(async () => ({})), resize: vi.fn() };
  const mcp = {
    catalogue: async () => ({ success: true, servers: [{ id: "github", name: "GitHub", description: "Issues" }] }),
    config: async () => ({ success: true, config: { github: { enabled: false, env: { TOKEN: "sk-secret" }, arguments: {} } } }),
    enabled: async () => ({ success: true, ids: [] }),
    running: async () => ({ success: true, servers: [] }),
    save: vi.fn(async () => ({ success: true })),
    setEnabled: vi.fn(async () => ({ success: true })),
    start: vi.fn(async () => ({ success: false, state: { status: "error", error: "No token" } })),
  };
  window.draggy = {
    remote: {
      reply: async (reply: (typeof replies)[number]) => void replies.push(reply),
      push: async (push: (typeof pushes)[number]) => void pushes.push(push),
    },
    shell,
    git,
    mcp,
    skills: { list: async () => ({ success: true, skills: [] }) },
    files: { list: vi.fn(async () => ({ success: true, entries: [] })) },
  } as unknown as typeof window.draggy;

  const runs = {
    running: [] as string[],
    queues: {} as Record<string, { id: string; content: string }[]>,
    send: vi.fn(),
    enqueue: vi.fn(),
    removeQueued: vi.fn(),
    stop: vi.fn(),
    forget: vi.fn(),
    answerApproval: vi.fn(),
    answerQuestion: vi.fn(),
    setChatContext: vi.fn(),
    editMessage: vi.fn(),
  };
  const deps = {
    store: { sessions, getSession: (id: string) => sessions.find((one) => one.id === id), updateSession: vi.fn(), deleteSession: vi.fn() },
    runs,
    workspaces: [chatSpace, project] as unknown as Workspace[],
    setPermissionMode: vi.fn(),
    environment: {},
    indexedWorkspaces: [],
    settings: { ...defaultSettings, ...settings },
    updateSettings: vi.fn(),
    model: "gemma",
    selectChatModel: vi.fn(),
    commandsOutside: false,
    smart: "ready",
  } as unknown as HostDeps;
  const host = createRemoteHost(() => deps);
  let id = 0;
  const call = async (name: string, args: unknown = {}, deviceId = "phone") => {
    id += 1;
    await host.handle({ deviceId, id, name, args } as RemoteCall);
    return replies.at(-1)!;
  };
  return { host, call, runs, deps, pushes, shell, git, mcp };
}

function chat(patch: Partial<ChatSession>): ChatSession {
  return { id: "c1", title: "Fix the parser", workspaceId: "p1", messages: [message({})], updatedAt: 1, isGenerating: false, ...patch };
}

const waiting = message({ steps: [{ id: "s1", type: "approval", content: "", approval: { id: "a1", kind: "command", target: "npm test", tool: "run" } }] as never });

describe("requests from a paired device", () => {
  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => void vi.useRealTimers());

  it("remembers a level picked on the phone as the last pick, for its own side only", async () => {
    const { call, deps } = setup();
    await call("composer.set", { mode: "chat", effort: "auto" });
    await call("composer.set", { mode: "code", effort: "low" });
    expect(vi.mocked(deps.updateSettings).mock.calls).toEqual([
      [{ effort: "auto", defaultEffort: "auto" }],
      [{ codeEffort: "low", codeDefaultEffort: "low" }],
    ]);
  });

  it("has a level picked on the phone tried again, for the model of that side", async () => {
    const picked = vi.fn(async () => ({ success: true }));
    const { call } = setup([], { codeModel: "@openai/gpt-5.5" });
    Object.assign(window.draggy!, { providers: { levelPicked: picked } });
    await call("composer.set", { mode: "code", effort: "high" });
    await call("composer.set", { mode: "chat", effort: "high" });
    expect(picked.mock.calls).toEqual([["@openai/gpt-5.5", "high"]]);
  });

  it("refuses anything it does not name", async () => {
    const { call } = setup();
    for (const name of ["settings.set", "constructor", "__proto__", "toString", "keys.get"])
      expect((await call(name)).error).toBe("unknown");
  });

  it("never sends keys or other settings", async () => {
    const { call } = setup([], { customInstructions: ["sk-secret"], sshHosts: "sk-secret" });
    expect(JSON.stringify([await call("start"), await call("extensions.list")])).not.toContain("sk-secret");
  });

  it("takes an answer for this once or this session, never a lasting one", async () => {
    const { call, runs } = setup([chat({ messages: [waiting] })]);
    for (const answer of ["workspace", "sandbox", "always"])
      expect((await call("chats.approve", { approvalId: "a1", answer })).error).toBe("invalid");
    expect((await call("chats.approve", { approvalId: "other", answer: "once" })).error).toBe("not_found");
    expect(runs.answerApproval).not.toHaveBeenCalled();
    await call("chats.approve", { approvalId: "a1", answer: "task" });
    expect(runs.answerApproval).toHaveBeenCalledWith("a1", "task");
  });

  it("lists a chat of a project in Chat with the other chats", async () => {
    const { call, deps } = setup([chat({ workspaceId: "thesis" })]);
    deps.workspaces = [deps.workspaces[0], { ...deps.workspaces[0], id: "thesis", name: "Thesis", kind: "chat" }, ...deps.workspaces.slice(1)];
    const started = (await call("start")).value as { state: { defaultWorkspaceId: string; projects: { id: string }[] }; chats: { workspaceId: string }[] };
    expect(started.chats.map((one) => one.workspaceId)).toEqual([started.state.defaultWorkspaceId]);
    expect(started.state.projects.map((one) => one.id)).not.toContain("thesis");
  });

  it("stays inside the projects registered here", async () => {
    const { call, shell } = setup([chat({ workspaceId: "gone" })]);
    for (const [name, args] of [
      ["files.list", { workspaceId: "C:/", path: "" }],
      ["files.list", { workspaceId: "default", path: "" }],
      ["terminal.open", { workspaceId: "default", cols: 80, rows: 24 }],
      ["chats.open", { chatId: "c1" }],
      ["chats.create", { workspaceId: "gone", text: "Hi", attachments: [] }],
    ] as const)
      expect((await call(name, args)).error).toBe("not_found");
    expect(shell.open).not.toHaveBeenCalled();
  });

  it("runs a message with its own project's live permission and model", async () => {
    const { call, runs } = setup([chat({})], { codeModel: "qwen" });
    await call("chats.send", { chatId: "c1", text: "Run it", attachments: [] });
    expect(runs.setChatContext).toHaveBeenCalledWith(
      "c1",
      expect.objectContaining({ workspaceId: "p1", model: "qwen" }),
    );
    const context = runs.setChatContext.mock.calls[0][1];
    expect(context.permission).toBeUndefined();
    // A drawing on the phone is a still picture, so the model must not count on its scripts.
    expect(context.environment.drawingScripts).toBe(false);
    expect(context.getPermission().mode).toBe("ask");
    expect(runs.send).toHaveBeenCalledWith("c1", "Run it", [], undefined, undefined, "phone");
  });

  it("caps a chat outside a project below full access", async () => {
    const { call, runs } = setup();
    await call("chats.create", { workspaceId: "default", text: "Hi", attachments: [] });
    expect(runs.setChatContext.mock.calls[0][1].getPermission().mode).toBe("turbo");
    expect((await call("projects.permission", { workspaceId: "default", mode: "auto" })).error).toBe("invalid");
  });

  it("clears context on unqueue when no phone turn is active, and skips placing on refused regenerate", async () => {
    const { call, runs } = setup([chat({})], { codeModel: "qwen" });
    runs.running = ["c1"];
    runs.queues = { c1: [{ id: "q1", content: "queued" }] };
    await call("chats.send", { chatId: "c1", text: "queued", attachments: [] });
    runs.queues = {};
    await call("chats.unqueue", { chatId: "c1", itemId: "q1" });
    expect(runs.setChatContext).toHaveBeenLastCalledWith("c1", null);

    runs.setChatContext.mockClear();
    runs.running = [];
    expect((await call("chats.regenerate", { chatId: "c1", messageId: "missing" })).error).toBe("not_found");
    expect(runs.setChatContext).not.toHaveBeenCalled();
  });

  it("allows any paired device to answer a pending approval", async () => {
    const { call, runs } = setup([chat({ messages: [waiting] })]);
    const reply = await call("chats.approve", { approvalId: "a1", answer: "once" }, "second-device");
    expect(reply.error).toBeUndefined();
    expect(runs.answerApproval).toHaveBeenCalledWith("a1", "once");
  });

  it("lets a device approve or turn down a research plan, and marks its chat as waiting", async () => {
    const plan = { question: "Q?", subQuestions: ["One"], depth: "quick", sources: ["web"] } as const;
    const step = { id: "p1", type: "research_plan", content: "", isComplete: false, question: { id: "p1", text: "", options: ["approve"], multiple: false }, researchPlan: plan };
    const { call, runs } = setup([chat({ messages: [message({ steps: [step as never] })] })]);
    runs.running = ["c1"];
    expect((await call("start")).value).toMatchObject({ chats: [{ id: "c1", status: "waiting" }] });
    const reply = { choices: ["approve"], text: JSON.stringify({ ...plan, depth: "standard" }) };
    expect((await call("chats.answer", { questionId: "p1", reply })).error).toBeUndefined();
    expect(runs.answerQuestion).toHaveBeenLastCalledWith("p1", reply);
    expect((await call("chats.answer", { questionId: "p1", reply: null })).error).toBeUndefined();
    expect(runs.answerQuestion).toHaveBeenLastCalledWith("p1", null);
  });

  it("keeps running chats when offline but stops only the revoked device's turn", async () => {
    const { call, host, runs, shell } = setup();
    await call("chats.create", { workspaceId: "p1", text: "Hi", attachments: [] });
    await call("terminal.open", { workspaceId: "p1", cols: 80, rows: 24 });
    host.keep([], ["phone"]);
    expect(shell.close).toHaveBeenCalledWith("t1");
    expect(runs.stop).not.toHaveBeenCalled();
    host.keep([], []);
    expect(runs.stop).toHaveBeenCalledOnce();
  });

  it("reads updated permission mode and rules dynamically when getPermission is called", async () => {
    const { call, runs, deps } = setup([chat({})], { permissionRules: [] });
    await call("chats.send", { chatId: "c1", text: "Run it", attachments: [] });
    const context = runs.setChatContext.mock.calls[0][1];
    expect(context.getPermission()).toMatchObject({ mode: "ask", rules: [] });
    // Replace the workspace object rather than mutating it, so a frozen reference fails.
    deps.workspaces = deps.workspaces.map((one) =>
      one.id === "p1" ? ({ ...one, permissionMode: "plan" } as Workspace) : one,
    );
    deps.settings = {
      ...deps.settings,
      permissionRules: [{ effect: "deny", kind: "command", value: "git push" }],
    };
    expect(context.getPermission()).toMatchObject({
      mode: "plan",
      rules: [{ value: "git push" }],
    });
  });

  it("propagates projects.permission to runs.setProjectMode", async () => {
    const { call, runs } = setup();
    const setProjectMode = vi.fn();
    Object.assign(runs, { setProjectMode });
    await call("projects.permission", { workspaceId: "p1", mode: "ask" });
    expect(setProjectMode).toHaveBeenCalledWith("p1", "ask");
    await call("projects.permission", { workspaceId: "p1", mode: "smart" });
    expect(setProjectMode).toHaveBeenLastCalledWith("p1", "smart");
    // A phone still on an older page. It holds as the rule it was, and smartMove.ts moves what is saved.
    await call("projects.permission", { workspaceId: "p1", mode: "acceptEdits" });
    expect(setProjectMode).toHaveBeenLastCalledWith("p1", "acceptEdits");
    expect((await call("projects.permission", { workspaceId: "p1", mode: "newer" })).error).toBe("invalid");
    expect(setProjectMode).toHaveBeenCalledTimes(3);
  });

  it("tells the phone when a second start closes its terminals", async () => {
    const { call, host, pushes } = setup();
    await call("terminal.open", { workspaceId: "p1", cols: 80, rows: 24 });
    await call("start");
    host.terminalExit("t1", 0);
    expect(pushes.filter((one) => one.name === "terminal")).toEqual([
      { deviceId: "phone", name: "terminal", value: { terminalId: "t1", exitCode: 0 } },
    ]);
  });

  it("leaves a running routine the limits it started with", async () => {
    const { call, runs } = setup([chat({})], { routines: [{ id: "r1", lastChatId: "c1", lastStatus: "running" }] });
    runs.running = ["c1"];
    await call("chats.send", { chatId: "c1", text: "Also this", attachments: [] });
    expect(runs.enqueue).toHaveBeenCalled();
    expect(runs.setChatContext).not.toHaveBeenCalled();
  });

  it("lets a device type only in the terminals it opened, and closes them when it leaves", async () => {
    const { call, host, shell, pushes } = setup();
    await call("terminal.open", { workspaceId: "p1", cols: 80, rows: 24 });
    expect((await call("terminal.write", { terminalId: "t1", data: "rm" }, "laptop")).error).toBe("not_found");
    expect(shell.write).not.toHaveBeenCalled();
    host.terminalData("t1", "$ ");
    host.terminalData("t9", "from this computer");
    expect(pushes).toEqual([{ deviceId: "phone", name: "terminal", value: { terminalId: "t1", data: "$ " } }]);
    host.keep(["laptop"]);
    expect(shell.close).toHaveBeenCalledWith("t1");
  });

  it("closes a terminal that opens after its device has left", async () => {
    const { call, host, shell } = setup();
    let opened = (_answer: { success: boolean; id: string }) => {};
    shell.open.mockReturnValueOnce(new Promise((resolve) => void (opened = resolve)));
    const answer = call("terminal.open", { workspaceId: "p1", cols: 80, rows: 24 });
    host.keep([]);
    opened({ success: true, id: "t7" });
    expect((await answer).error).toBe("offline");
    expect(shell.close).toHaveBeenCalledWith("t7");
  });

  it("reads the diffs with the status it already sent and refuses a path that did not change", async () => {
    const { call, git } = setup();
    await call("git.status", { workspaceId: "p1" });
    expect((await call("git.diff", { workspaceId: "p1", path: "src/a.ts" })).value).toBe("+1");
    await call("git.diff", { workspaceId: "p1", path: "src/b.ts" });
    expect(git.status).toHaveBeenCalledTimes(1);
    expect(git.diff.mock.calls).toEqual([["p1", "src/a.ts", false, false], ["p1", "src/b.ts", true, false]]);
    expect((await call("git.diff", { workspaceId: "p1", path: "src" })).error).toBe("not_found");
  });

  it("commits only the files that were picked, never a folder that holds more", async () => {
    const { call, git } = setup();
    expect((await call("git.commit", { workspaceId: "p1", message: "Fix it", paths: ["src"] })).error).toBe("invalid");
    expect(git.stage).not.toHaveBeenCalled();
    await call("git.commit", { workspaceId: "p1", message: "Fix it", paths: ["src/a.ts"] });
    expect(git.unstage).toHaveBeenCalledWith("p1", ["src/b.ts"]);
    expect(git.stage).toHaveBeenCalledWith("p1", ["src/a.ts"]);
    expect(git.commit).toHaveBeenCalledWith("p1", "Fix it");
  });

  it("sends the text of the version on screen and only counts the others", () => {
    const versions = [{ content: "first" }, { content: "second" }];
    expect(projectMessage(message({ versions, currentVersionIndex: 0 })).versions?.map(({ content }) => content)).toEqual(["first", ""]);
  });

  it("says why an extension did not start", async () => {
    const { call, mcp } = setup();
    const answer = await call("extensions.set", { kind: "mcp", id: "github", on: true });
    expect(mcp.save).toHaveBeenCalledWith("github", expect.objectContaining({ enabled: true, env: { TOKEN: "sk-secret" } }));
    expect(answer.value).toEqual([expect.objectContaining({ id: "github", error: "No token" })]);
    expect((await call("extensions.set", { kind: "mcp", id: "unknown", on: true })).error).toBe("not_found");
  });

  it("switches no server from a device while the saved servers cannot be read", async () => {
    const { call, mcp } = setup();
    const unread = "Draggy could not read the MCP settings. Try again.";
    mcp.config = async () => ({ success: false, error: unread, config: {} }) as unknown as Awaited<ReturnType<typeof mcp.config>>;
    expect((await call("extensions.list", {})).error).toBe(unread);
    expect((await call("extensions.set", { kind: "mcp", id: "github", on: true })).error).toBe(unread);
    expect(mcp.save).not.toHaveBeenCalled();
  });

  it("sends only the messages that changed", async () => {
    const first = message({ id: "m1", role: "user", content: "Hi" });
    const sessions = [chat({ messages: [first, message({ id: "m2", content: "He" })] })];
    const { call, host, pushes } = setup(sessions);
    await call("chats.open", { chatId: "c1" });
    host.sync();
    vi.runAllTimers();
    pushes.length = 0;
    sessions[0] = { ...sessions[0], messages: [first, message({ id: "m2", content: "Hello" })] };
    host.sync();
    host.sync();
    vi.runAllTimers();
    const chats = pushes.filter((one) => one.name === "chat");
    expect(chats).toHaveLength(1);
    expect(chats[0].value).toMatchObject({ order: ["m1", "m2"], messages: [{ id: "m2", content: "Hello" }] });
  });

  it("marks a chat that waits for an answer", async () => {
    const { call, runs } = setup([chat({ messages: [waiting] })]);
    runs.running = ["c1"];
    expect((await call("start")).value).toMatchObject({ chats: [{ id: "c1", status: "waiting" }] });
  });
});

it("drops what only the model needs from a message", () => {
  const shown = projectMessage(
    message({
      provider_state: { secret: 1 } as never,
      toolResults: ["raw"],
      tail: [message({})],
      attachments: [{ name: "notes.txt", type: "text/plain", content: "private" }],
      steps: [{ id: "s", type: "command", content: "x".repeat(50_000) }],
    }),
  );
  expect(shown).not.toHaveProperty("provider_state");
  expect(shown).not.toHaveProperty("toolResults");
  expect(shown).not.toHaveProperty("tail");
  expect(shown.attachments?.[0].content).toBe("");
  expect(shown.steps?.[0].content.length).toBeLessThan(41_000);
});

describe("turning on what a model was detected without", () => {
  it("is remembered on the PC, listed to the phone and can be taken back", async () => {
    const { call } = setup();
    Object.assign(window.draggy!, {
      gguf: { listModels: async () => [{ filename: "gemma.gguf", size: 1, capabilities: ["completion"] }] },
    });
    const listed = (await call("models.list")).value as RemoteModelGroup[];
    const model = listed[0].models[0];
    expect(model).toMatchObject({ tools: false, forced: [] });

    const on = (await call("models.force", { model: model.ref, capability: "tools", on: true })).value as RemoteModelGroup[];
    expect(on[0].models[0]).toMatchObject({ tools: true, thinking: false, forced: ["tools"] });

    const off = (await call("models.force", { model: model.ref, capability: "tools", on: false })).value as RemoteModelGroup[];
    expect(off[0].models[0]).toMatchObject({ tools: false, forced: [] });
  });

  it("is not needed for what nobody knows about a provider's model", async () => {
    const { call } = setup();
    const model = (id: string, unknown: string[]) => ({ id, ref: `@c1/${id}`, name: id, capabilities: ["completion"], unknown, cloud: true, pinned: true, noise: false, override: null });
    Object.assign(window.draggy!, {
      providers: {
        list: async () => [{ id: "c1", label: "Mine", kind: "cloud", type: "custom", enabled: true, pinnedModels: ["unlisted", "plain"] }],
        models: async () => ({ success: true, models: [model("unlisted", ["tools", "thinking"]), model("plain", [])] }),
      },
    });
    const groups = (await call("models.list")).value as RemoteModelGroup[];
    expect(groups.flatMap((group) => group.models)).toMatchObject([
      { name: "unlisted", tools: true, thinking: true },
      { name: "plain", tools: false, thinking: false },
    ]);
  });

  it("refuses a model that is not listed and anything but tools and thinking", async () => {
    const { call } = setup();
    expect((await call("models.force", { model: "ghost", capability: "tools", on: true })).error).toBe("not_found");
    expect((await call("models.force", { model: "ghost", capability: "vision", on: true })).error).toBe("invalid");
  });
});
