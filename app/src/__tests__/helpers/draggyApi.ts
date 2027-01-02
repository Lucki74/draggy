import { vi } from "vitest";
import type {
  BrowserDriverStatus,
  ChatStateEvent,
  LocalVoiceApi,
  LocalVoiceCutpoint,
  LocalVoiceDownloadProgress,
  LocalVoiceEngineFailure,
  LocalVoiceHearingState,
  LocalVoiceStatus,
  LocalVoiceTtsDone,
  LocalVoiceTtsFrame,
  LocalVoiceUtterance,
  Attachment,
} from "../../types";
import type { CoreAgentEvent } from "../../agent/coreBridge";
import type { CoreTaskCommand, CoreTasksEvent } from "../../agent/coreTasks";

/** A stand-in for the preload bridge. Component tests need the whole surface to exist, and only
 * ever care about two or three calls of it. */

type Listener<T> = (value: T) => void;

/** One channel, with the disposer semantics the real preload has. */
export class Channel<T> {
  private listeners = new Set<Listener<T>>();

  subscribe = (callback: Listener<T>) => {
    this.listeners.add(callback);
    // Returning the Set's boolean would hand React something it cannot call.
    return () => {
      this.listeners.delete(callback);
    };
  };

  emit(value: T) {
    for (const listener of [...this.listeners]) listener(value);
  }

  get count() {
    return this.listeners.size;
  }
}

/** The local voice stack as Rust answers when all is well, with each event in the test's hands. */
export function fakeLocalVoice() {
  const status: LocalVoiceStatus = {
    supported: true,
    installed: false,
    downloading: false,
    active: false,
    totalBytes: 590e6,
    downloadedBytes: 0,
    missingFiles: ["cohere-transcribe-2.0-nano-Q8_0.gguf"],
    voices: ["Miles", "Easton", "Russell", "Trevor", "Micah", "Preston", "Sterling"],
    defaultVoice: "Miles",
    activeVoice: "Miles",
    modelsDir: "/models/voice",
  };
  const downloadProgress = new Channel<LocalVoiceDownloadProgress>();
  const bargeIn = new Channel<LocalVoiceCutpoint & { interrupted: true }>();
  const utterance = new Channel<LocalVoiceUtterance>();
  const hearingState = new Channel<{ state: LocalVoiceHearingState }>();
  const ttsFrames = new Channel<LocalVoiceTtsFrame>();
  const ttsDone = new Channel<LocalVoiceTtsDone>();
  const engineFailed = new Channel<LocalVoiceEngineFailure>();
  const done = async () => ({ success: true });
  const api = {
    status: vi.fn<LocalVoiceApi["status"]>(async () => ({ ...status })),
    download: vi.fn<LocalVoiceApi["download"]>(done),
    cancelDownload: vi.fn<LocalVoiceApi["cancelDownload"]>(done),
    open: vi.fn<LocalVoiceApi["open"]>(async (options) => ({
      success: true,
      sampleRate: 24000,
      voices: status.voices,
      activeVoice: options?.voice ?? "Miles",
      defaultVoice: "Miles",
    })),
    close: vi.fn<LocalVoiceApi["close"]>(done),
    feed: vi.fn<LocalVoiceApi["feed"]>(async () => ({ prob: 0, speaking: false })),
    commit: vi.fn<LocalVoiceApi["commit"]>(done),
    resetHearing: vi.fn<LocalVoiceApi["resetHearing"]>(done),
    speakStart: vi.fn<LocalVoiceApi["speakStart"]>(done),
    speakPush: vi.fn<LocalVoiceApi["speakPush"]>(done),
    speakFlush: vi.fn<LocalVoiceApi["speakFlush"]>(done),
    speakStop: vi.fn<LocalVoiceApi["speakStop"]>(async ({ turnId, playedS, interrupted }) => ({
      turnId,
      interrupted: interrupted ?? false,
      interruptedAtS: playedS ?? 0,
      spoken: "",
      unspoken: "",
      wordsHeard: 0,
    })),
    playbackProgress: vi.fn<LocalVoiceApi["playbackProgress"]>(),
    voices: vi.fn<LocalVoiceApi["voices"]>(async () => ({ voices: status.voices, active: "Miles", default: "Miles" })),
    setVoice: vi.fn<LocalVoiceApi["setVoice"]>(async (name) => ({ success: true, voice: name })),
    preview: vi.fn<LocalVoiceApi["preview"]>(async () => ({ success: true, pcm: [0, 16384], sampleRate: 24000 })),
    onDownloadProgress: downloadProgress.subscribe,
    onBargeIn: bargeIn.subscribe,
    onUtterance: utterance.subscribe,
    onHearingState: hearingState.subscribe,
    onTtsFrames: ttsFrames.subscribe,
    onTtsDone: ttsDone.subscribe,
    onEngineFailed: engineFailed.subscribe,
  } satisfies LocalVoiceApi;
  return { api, status, downloadProgress, bargeIn, utterance, hearingState, ttsFrames, ttsDone, engineFailed };
}

export interface FakeApi {
  localVoice: ReturnType<typeof fakeLocalVoice>;
  updater: Channel<Record<string, unknown>>;
  mcp: Channel<Record<string, unknown>>;
  /** The page the splash asked the main window to open on. */
  bootOpen: Channel<string>;
  /** A click on a system notification, with the chat it was about. */
  notifyOpen: Channel<string>;
  /** Main asking the renderer to show the Browser pane. */
  browserPaneOpen: Channel<void>;
  /** A browser driver status main found without being asked. */
  browserDriverStatus: Channel<BrowserDriverStatus>;
  /** The engine and model downloads' shared progress channel. */
  ggufProgress: Channel<Record<string, unknown>>;
  /** Chats whose stored state changed outside the window. */
  chatState: Channel<ChatStateEvent>;
  /** What Rust tells the window about the commands a core turn runs: started, printed, ended. */
  commandStart: Channel<{ runId: string; command: string; shell: string | null; chatId: string }>;
  commandOutput: Channel<{ runId: string; chunk: string }>;
  commandEnd: Channel<{ runId: string; status: "done" | "failed" | "stopped"; exitCode: number | null; shell: string | null }>;
  /** What the pane told main, in order: rectangles and visibility. */
  paneCalls: unknown[];
  updaterState: Record<string, unknown>;
  install: ReturnType<typeof vi.fn>;
  check: ReturnType<typeof vi.fn>;
  created: { filename: string; content: string }[];
  /** What workspaces.list answers. Empty leaves the app on its stand-in default workspace. */
  workspaces: Record<string, unknown>[];
  savedWorkspaces: Record<string, unknown>[];
  /** The setup's record as the fake main holds it, and the paths it was completed with. */
  onboardingRecord: Record<string, unknown> | null;
  completed: string[];
  resets: number;
  /** What cli.status answers (null hides the row), what install and remove answer, and the calls made. */
  cliLink: Record<string, unknown> | null;
  cliChange: { success: boolean; error?: string; command?: string };
  cliCalls: string[];
  /** The app's agent loop: what the window sent it, by channel, and its event channel. */
  agentCalls: { channel: "task" | "hostReply" | "abort" | "approve" | "answer" | "sandbox" | "stopSubagent" | "messageSubagent"; payload: Record<string, unknown> }[];
  agentEvents: Channel<CoreAgentEvent>;
  /** What the Rust task manager tells the window. */
  agentTasks: Channel<CoreTasksEvent>;
  /** What `agent.task` answers as its value, by command. */
  taskValue: (command: CoreTaskCommand) => unknown;
  /** The stored files of unsent messages, by draft. */
  draftFiles: Map<string, (Attachment & { hash: string })[]>;
  /** The field-level chat writes the window made, in order. */
  chatCalls: { channel: "patchMeta" | "importQueues"; args: unknown[] }[];
}

/** Anything not spelled out below answers with an empty result rather than throwing, so a component
 * can call the parts of the bridge it likes. */
function stub(): unknown {
  return new Proxy(() => {}, {
    get: (_target, key) => {
      if (key === "then") return undefined;
      return stub();
    },
    apply: () => Promise.resolve({}),
  });
}

export function installFakeDraggyApi(): FakeApi {
  const updater = new Channel<Record<string, unknown>>();
  const mcp = new Channel<Record<string, unknown>>();
  const bootOpen = new Channel<string>();
  const notifyOpen = new Channel<string>();
  const browserPaneOpen = new Channel<void>();
  const browserDriverStatus = new Channel<BrowserDriverStatus>();
  const ggufProgress = new Channel<Record<string, unknown>>();
  const chatState = new Channel<ChatStateEvent>();
  const commandStart: FakeApi["commandStart"] = new Channel();
  const commandOutput: FakeApi["commandOutput"] = new Channel();
  const commandEnd: FakeApi["commandEnd"] = new Channel();
  const agentEvents = new Channel<CoreAgentEvent>();
  const agentTasks = new Channel<CoreTasksEvent>();
  const fake: FakeApi = {
    localVoice: fakeLocalVoice(),
    updater,
    mcp,
    bootOpen,
    notifyOpen,
    browserPaneOpen,
    browserDriverStatus,
    ggufProgress,
    chatState,
    commandStart,
    commandOutput,
    commandEnd,
    paneCalls: [],
    updaterState: { status: "idle", version: null, percent: 0, error: null },
    install: vi.fn(async () => ({})),
    check: vi.fn(async () => ({})),
    created: [],
    workspaces: [],
    savedWorkspaces: [],
    onboardingRecord: null,
    completed: [],
    resets: 0,
    cliLink: null,
    cliChange: { success: true },
    cliCalls: [],
    agentCalls: [],
    agentEvents,
    agentTasks,
    taskValue: () => null,
    draftFiles: new Map(),
    chatCalls: [],
  };
  const agentCall = (channel: FakeApi["agentCalls"][number]["channel"], answer: (payload: Record<string, unknown>) => unknown) =>
    async (payload: Record<string, unknown>) => {
      fake.agentCalls.push({ channel, payload });
      return answer(payload);
    };

  const api = {
    agent: {
      task: agentCall("task", (payload) => ({ success: true, value: fake.taskValue(payload as unknown as CoreTaskCommand) })),
      hostReply: agentCall("hostReply", () => ({ success: true, resolved: true })),
      onTasks: agentTasks.subscribe,
      abort: agentCall("abort", () => ({ success: true, aborted: true })),
      approve: agentCall("approve", () => ({ success: true, resolved: true })),
      answer: agentCall("answer", () => ({ success: true, resolved: true })),
      sandbox: agentCall("sandbox", () => ({ success: true, resolved: true })),
      stopSubagent: agentCall("stopSubagent", () => ({ success: true, stopped: true })),
      messageSubagent: agentCall("messageSubagent", () => ({ success: true, queued: true })),
      onEvent: agentEvents.subscribe,
    },
    // No sandbox image is set up and the sandbox reads ready; the rest of the sandbox bridge answers like any other stub.
    sandbox: new Proxy({ image: async () => null, status: async () => ({ state: "ready" }) } as Record<string, unknown>, {
      get: (target, key) => (key in target ? target[key as string] : stub()),
    }),
    keyring: new Proxy({ onOpened: () => () => {} } as Record<string, unknown>, {
      get: (target, key) => (key in target ? target[key as string] : stub()),
    }),
    // The core runtime's command events, sent through the fake's own channels.
    commands: new Proxy({ onOutput: commandOutput.subscribe, onBlockStart: commandStart.subscribe, onBlockEnd: commandEnd.subscribe } as Record<string, unknown>, {
      get: (target, key) => (key in target ? target[key as string] : stub()),
    }),
    providers: {
      list: async () => [],
      catalog: async () => [],
      scan: async () => ({ success: true, servers: [] }),
    },
    updater: {
      state: async () => fake.updaterState,
      check: async () => fake.updaterState,
      install: fake.install,
      onState: updater.subscribe,
    },
    mcp: {
      catalogue: async () => ({ servers: [] }),
      config: async () => ({ config: {} }),
      running: async () => ({ servers: [] }),
      save: async () => ({}),
      start: async () => ({}),
      stop: async () => ({}),
      startEnabled: async () => ({ servers: [] }),
      enabled: async () => ({ success: true, ids: [] }),
      setEnabled: async () => ({ success: true, ids: [] }),
      search: async () => ({ success: true, entries: [] }),
      signIn: async () => ({ success: true }),
      signOut: async () => ({ success: true }),
      call: async () => ({}),
      onState: mcp.subscribe,
    },
    // Windows' WebView2, so the settings row stays hidden unless a test says otherwise.
    browserDriver: {
      status: async () => ({ state: "ready", engine: "webview2", version: null }),
      install: async () => ({ success: true }),
      cancel: async () => ({ success: true }),
      remove: async () => ({ success: true }),
      onProgress: () => () => {},
      onStatus: browserDriverStatus.subscribe,
    },
    createFile: async (filename: string, content: string) => {
      fake.created.push({ filename, content });
      return { success: true, filepath: `C:\files\${filename}` };
    },
    // Subscriptions have to hand back a disposer: React calls what an effect
    // returns, and the catch-all below answers with a promise.
    onBootModel: () => () => {},
    onBootOpen: bootOpen.subscribe,
    onNotifyOpen: notifyOpen.subscribe,
    gguf: new Proxy({ onProgress: ggufProgress.subscribe, onStage: () => () => {} } as Record<string, unknown>, {
      get: (target, key) => (key in target ? target[key as string] : stub()),
    }),
    onDownloadProgress: () => () => {},
    onBeforeQuit: () => () => {},
    onReloadKey: () => () => {},
    onWindowClosed: () => () => {},
    appInfo: async () => ({ version: "1.2.4", packaged: true }),
    scrubLogs: async (text: string) => text,
    apiServer: {
      status: async () => ({
        success: true,
        enabled: false,
        port: 11500,
        running: false,
        mode: "agent",
        baseUrl: "http://127.0.0.1:11500/v1",
        key: null,
        error: null,
        settings: {
          maxParallel: 2,
          queueWaitSecs: 60,
          requestTimeoutSecs: 600,
          maxBodyMb: 32,
          defaultModel: "",
          aliases: {},
          listCloudModels: false,
          agentWebTools: true,
          systemPrompt: "",
          sendReasoning: false,
          sampling: {},
          extraEngineArgs: "",
          allowedOrigins: [],
          ollamaNoKey: false,
          logRequests: true,
          logSize: 50,
        },
      }),
      configure: async () => ({}),
      regenerateKey: async () => ({}),
      log: async () => [],
      clearLog: async () => ({ success: true }),
      ready: () => {},
      onRequest: () => () => {},
      onAbort: () => () => {},
      onPrepare: () => () => {},
      prepared: () => {},
      text: () => {},
      model: () => {},
      done: () => {},
      failed: () => {},
    },
    files: {
      list: async () => ({ success: true, entries: [] }),
      onChanged: () => () => {},
    },
    git: {
      status: async () => ({ success: true, available: false, isRepo: false }),
      changes: async () => ({ success: true, files: [] }),
    },
    workspaces: {
      list: async () => ({ success: true, workspaces: fake.workspaces }),
      save: async (workspace: Record<string, unknown>) => {
        fake.savedWorkspaces.push(workspace);
        return { success: true, workspace };
      },
      remove: async () => ({ success: true, deleted: 0 }),
      pickFolder: async () => ({ success: false, cancelled: true }),
    },
    // No saved or resumable research; the live-run calls answer like any other stub, and the push channel unsubscribes.
    research: new Proxy(
      {
        list: async () => ({ success: true, runs: [] }),
        resumable: async () => ({ success: true, runs: [] }),
        onRunUpdated: () => () => {},
      } as Record<string, unknown>,
      { get: (target, key) => (key in target ? target[key as string] : stub()) },
    ),
    // No stored queues; the field-level writes answer like any other stub.
    chats: new Proxy(
      {
        loadQueues: async () => ({ success: true, queues: {} }),
        onState: chatState.subscribe,
        loadDraftFiles: async (draft: string) => ({ success: true, files: fake.draftFiles.get(draft) ?? [], gone: [] }),
        saveDraftFiles: async (draft: string, files: (Omit<Attachment, "content"> & { content?: string; hash?: string })[]) => {
          const stored = [...fake.draftFiles.values()].flat();
          const whole = files.map((file) => ({ ...file, content: file.content ?? stored.find(({ hash }) => hash === file.hash)?.content }));
          if (whole.some((file) => file.content === undefined)) return { success: false, unknown: true };
          const kept = whole.map(({ name, type, content }) => ({ name, type, content: content!, hash: `hash of ${content}` }));
          fake.draftFiles.set(draft, kept);
          return { success: true, hashes: kept.map(({ hash }) => hash) };
        },
        patchMeta: async (...args: unknown[]) => {
          fake.chatCalls.push({ channel: "patchMeta", args });
          return { success: true, updated: true };
        },
        importQueues: async (...args: unknown[]) => {
          fake.chatCalls.push({ channel: "importQueues", args });
          return { success: true, imported: 0 };
        },
      } as Record<string, unknown>,
      { get: (target, key) => (key in target ? target[key as string] : stub()) },
    ),
    projectFiles: {
      list: async () => ({ success: true, files: [], folder: "" }),
      turn: async () => ({ success: true }),
    },
    library: {
      stats: async () => ({ stats: null }),
      list: async () => ({ success: true, sources: [] }),
      stack: async () => ({ success: true, settings: { embedder: { kind: "local" }, store: { kind: "embedded" } }, keys: { embedder: { hasKey: false }, store: { hasKey: false } } }),
      onProgress: () => () => {},
    },
    // A chat shown in the app is saved a moment later, so a missing call here fails only on a slow machine.
    db: {
      stats: async () => ({ stats: null }),
      set: async () => ({ success: true }),
      setAside: async () => ({ providers: [], mcp: [], settings: [], projects: [], apiServer: [], skills: [] }),
      saveChat: async () => ({ success: true }),
      saveMessages: async () => ({ success: true }),
    },
    sd: {
      status: async () => ({
        success: true,
        installed: false,
        runner: null,
        runners: ["vulkan", "cpu"],
        defaultRunner: "vulkan",
        model: "",
        models: [],
        ready: false,
      }),
      configure: async () => ({ success: true }),
      cancel: async () => ({ success: true }),
      unusedParts: async () => [],
      onProgress: () => () => {},
    },
    remote: new Proxy({ onCall: () => () => {}, onStatus: () => () => {} } as Record<string, unknown>, {
      get: (target, key: string) => target[key] ?? (async () => ({ success: true })),
    }),
    shell: new Proxy({ onData: () => () => {}, onExit: () => () => {} } as Record<string, unknown>, {
      get: (target, key: string) => target[key] ?? (async () => ({ success: true })),
    }),
    browserBar: {
      action: async () => ({ success: true }),
      setMenuOpen: async () => ({ success: true }),
      setAdblock: async (enabled: boolean) => ({ success: true, enabled }),
      onState: () => () => {},
    },
    browserPane: {
      setBounds: async (rect: unknown) => {
        fake.paneCalls.push(rect);
        return { success: true };
      },
      setVisible: async (visible: boolean) => {
        fake.paneCalls.push(visible);
        return { success: true };
      },
      closed: async () => {
        fake.paneCalls.push("closed");
        return { success: true };
      },
      onOpen: browserPaneOpen.subscribe,
      tabs: async () => ({ success: true, tabs: [] }),
      onTabs: () => () => {},
    },
    browserAgent: {
      stop: async () => ({ success: true }),
      release: async () => ({ success: true }),
      pause: async () => ({ success: true }),
      resume: async () => ({ success: true }),
      takeOver: async () => ({ success: true }),
      sendInput: async () => ({ success: true }),
      onState: () => () => {},
      onConsent: () => () => {},
      answerConsent: async () => ({ success: true }),
    },
    cli: {
      status: async () => fake.cliLink,
      install: async () => {
        fake.cliCalls.push("install");
        if (fake.cliChange.success) fake.cliLink = { ...fake.cliLink, state: "linked" };
        return fake.cliChange;
      },
      remove: async () => {
        fake.cliCalls.push("remove");
        if (fake.cliChange.success) fake.cliLink = { ...fake.cliLink, state: "free" };
        return fake.cliChange;
      },
    },
    voice: fake.localVoice.api,
    modelLocation: {
      state: async () => ({ current: "/models", chosen: false, locked: false, candidates: [] }),
      set: async () => ({ success: true }),
      pick: async () => ({ success: false }),
    },
    onboarding: {
      state: async () => ({ plan: "done", record: fake.onboardingRecord }),
      start: async () => {
        fake.onboardingRecord ??= { version: 1, status: "in-progress" };
        return { success: true, record: fake.onboardingRecord };
      },
      complete: async (path: string) => {
        fake.completed.push(path);
        fake.onboardingRecord = { version: 1, status: "done", path };
        return { success: true, record: fake.onboardingRecord };
      },
      reset: async () => {
        fake.resets++;
        return { success: true };
      },
    },
  };

  (window as unknown as { draggy: unknown }).draggy = new Proxy(api, {
    get: (target, key) =>
      key in target ? target[key as keyof typeof api] : stub(),
  });

  return fake;
}

export function clearFakeDraggyApi() {
  delete (window as unknown as { draggy?: unknown }).draggy;
}
