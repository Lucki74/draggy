/** The renderer's whole native API, built on any transport that matches `IpcLike`. */

import { whileUnfinished, type Unfinished } from "../reload/unfinished";
import { toBase64 } from "../utils";

/** The four calls the API needs. Listeners get `(event, value)`. */
export interface IpcLike {
  // The channel decides the reply type, and the declared API types it at each call site.
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  invoke(channel: string, ...args: unknown[]): Promise<any>;
  send(channel: string, ...args: unknown[]): void;
  on(channel: string, listener: (event: unknown, value: unknown) => void): Promise<void> | void;
  removeListener(channel: string, listener: (event: unknown, value: unknown) => void): void;
}

/** Several parts of the app can share a channel, so the disposer removes only this listener and
 * neither can silence the other. A channel past 20 listeners is the usual sign of an effect missing
 * its cleanup, so it logs once. */
const MAX_LISTENERS_PER_CHANNEL = 20;

/** Calls whose progress only this page follows: Rust may finish them, but after a reload nobody shows it. */
const FOLLOWED: Record<string, Unfinished> = {
  "gguf:download": "download",
  "largemodel:download": "download",
  "sd:download-repo": "download",
  "colibri:install": "download",
  "risk:install": "download",
  "sandbox:install": "download",
  "sandbox:installWsl": "download",
  "sandbox:pullDocker": "download",
  "browser-driver:install": "download",
  "heretic:build": "noLimits",
};

export function createDraggyApi(transport: IpcLike): NonNullable<Window["draggy"]> {
  const ipc: IpcLike = {
    invoke: (channel, ...args) => {
      const call = transport.invoke(channel, ...args);
      return FOLLOWED[channel] ? whileUnfinished(FOLLOWED[channel], call) : call;
    },
    send: (channel, ...args) => transport.send(channel, ...args),
    on: (channel, listener) => transport.on(channel, listener),
    removeListener: (channel, listener) => transport.removeListener(channel, listener),
  };
  const listenerCounts = new Map<string, number>();
  const warnedChannels = new Set<string>();
  const subscribe = (channel: string, callback: (value: never) => void) => {
    const listener = (_event: unknown, value: unknown) => callback(value as never);
    const ready = Promise.resolve(ipc.on(channel, listener));
    const count = (listenerCounts.get(channel) ?? 0) + 1;
    listenerCounts.set(channel, count);
    if (count > MAX_LISTENERS_PER_CHANNEL && !warnedChannels.has(channel)) {
      warnedChannels.add(channel);
      ipc.send("logs:write", {
        level: "WARN",
        context: "preload",
        message: "listener leak suspected",
        data: { channel, listeners: count },
      });
    }
    let removed = false;
    const unsubscribe = () => {
      ipc.removeListener(channel, listener);
      if (!removed) {
        removed = true;
        listenerCounts.set(channel, Math.max(0, (listenerCounts.get(channel) ?? 1) - 1));
      }
    };
    return Object.assign(unsubscribe, { ready });
  };

  /** Rust answers calls side by side, so a later one can overtake an earlier one. The pane's calls carry their number,
   * and one that comes in late is dropped. */
  let paneTurn = 0;
  const nextPaneTurn = () => ({ page: performance.timeOrigin, number: ++paneTurn });

  /** What the window runs before Draggy quits. It answers with none registered too, so a quit from
   * the startup screen does not sit out the timeout. */
  const beforeQuit = new Set<() => unknown>();
  const saveAll = async () => void (await Promise.allSettled([...beforeQuit].map(async (handler) => handler())));
  ipc.on("app:flush-saves", async () => {
    await saveAll();
    ipc.send("app:saves-flushed");
  });

  /** The model the splash booted. It can land before React subscribes, and a page waiting for it stayed blank. */
  let bootModel: string | null = null;
  ipc.on("boot-model", (_event, model) => {
    bootModel = typeof model === "string" ? model : null;
  });

  return {
    getSystemSpecs: () => ipc.invoke("get-system-specs"),
    colibri: {
      status: () => ipc.invoke("colibri:status"),
      install: () => ipc.invoke("colibri:install"),
      rollback: () => ipc.invoke("colibri:rollback"),
      health: () => ipc.invoke("colibri:health"),
      start: (options) => ipc.invoke("colibri:start", options),
      stop: () => ipc.invoke("colibri:stop"),
      onLoadPhase: (callback) => subscribe("colibri-load-phase", callback),
      onInstallProgress: (callback) => subscribe("colibri-install-progress", callback),
    },
    largeModel: {
      plan: (repo) => ipc.invoke("largemodel:plan", repo),
      download: (options) => ipc.invoke("largemodel:download", options),
      cancel: () => ipc.invoke("largemodel:cancel"),
      getMirrors: (modelId) => ipc.invoke("largemodel:mirrors-get", modelId),
      setMirrors: (modelId, paths) => ipc.invoke("largemodel:mirrors-set", modelId, paths),
      onProgress: (callback) => subscribe("largemodel-progress", callback),
    },
    heretic: {
      build: (options) => ipc.invoke("heretic:build", options),
      cancel: () => ipc.invoke("heretic:cancel"),
      onProgress: (callback) => subscribe("heretic-progress", callback),
    },
    risk: {
      status: () => ipc.invoke("risk:status"),
      install: () => ipc.invoke("risk:install"),
      remove: () => ipc.invoke("risk:remove"),
      rate: (segment, shell) => ipc.invoke("risk:rate", segment, shell),
      onProgress: (callback) => subscribe("risk-progress", callback),
    },
    lsp: {
      check: (workspaceId, paths, options) => ipc.invoke("lsp:check", workspaceId, paths, options),
      servers: () => ipc.invoke("lsp:servers"),
      settings: () => ipc.invoke("lsp:settings"),
      setWarnings: (on) => ipc.invoke("lsp:setWarnings", on),
    },
    repomap: {
      tool: (workspaceId, name, args) => ipc.invoke("repomap:tool", workspaceId, name, args),
    },
    aux: {
      route: (model) => ipc.invoke("aux:route", model),
    },
    notifyDone: (title, body, chatId) => ipc.invoke("notify:done", title, body, chatId),
    notifyShow: (title, body) => ipc.invoke("notify:show", title, body),
    onNotifyOpen: (callback) => subscribe("notify-open", callback),
    keepAwake: (on) => ipc.invoke("power:keep-awake", on),
    agent: {
      abort: (target) => ipc.invoke("agent:abort", target),
      approve: (payload) => ipc.invoke("agent:approve", payload),
      answer: (payload) => ipc.invoke("agent:answer", payload),
      sandbox: (payload) => ipc.invoke("agent:sandbox", payload),
      stopSubagent: (payload) => ipc.invoke("agent:subagent-stop", payload),
      messageSubagent: (payload) => ipc.invoke("agent:subagent-message", payload),
      onEvent: (callback) => subscribe("agent:event", callback),
      task: (command) => ipc.invoke("agent:task", command),
      hostReply: (reply) => ipc.invoke("agent:host-reply", reply),
      onTasks: (callback) => subscribe("agent:tasks", callback),
    },
    remote: {
      status: () => ipc.invoke("remote:status"),
      configure: (patch) => ipc.invoke("remote:configure", patch),
      pairStart: () => ipc.invoke("remote:pair-start"),
      pairCancel: () => ipc.invoke("remote:pair-cancel"),
      revoke: (deviceId) => ipc.invoke("remote:revoke", deviceId),
      revokeAll: () => ipc.invoke("remote:revoke-all"),
      reply: (reply) => ipc.invoke("remote:reply", reply),
      push: (push) => ipc.invoke("remote:push", push),
      onCall: (callback) => subscribe("remote-call", callback),
      onStatus: (callback) => subscribe("remote-status", callback),
    },
    tier: {
      catalog: (contextTokens) => ipc.invoke("tier:catalog", contextTokens),
      record: (sample) => ipc.invoke("tier:record", sample),
      report: () => ipc.invoke("tier:report"),
    },
    hardware: {
      probe: () => ipc.invoke("hardware:probe"),
      benchmark: (volume, options) => ipc.invoke("hardware:benchmark", volume, options),
      cancelBenchmark: () => ipc.invoke("hardware:cancel-benchmark"),
      onBenchmarkProgress: (callback) => subscribe("hardware-benchmark-progress", callback),
    },
    checkInternet: () => ipc.invoke("check-internet"),
    checkDiskSpace: () => ipc.invoke("check-disk-space"),

    searchWeb: (query) => ipc.invoke("search-web", query),
    searchWebDetailed: (query) => ipc.invoke("search-web-detailed", query),
    searchSource: (query, source) => ipc.invoke("search-source", query, source),
    setSearchConfig: (config) => ipc.invoke("set-search-config", config),
    setServiceKey: (id, key) => ipc.invoke("search:set-service-key", id, key),
    serviceKeyStatus: (id) => ipc.invoke("search:service-key-status", id),
    keyring: {
      status: () => ipc.invoke("keyring:status"),
      unlock: () => ipc.invoke("keyring:unlock"),
      use: (on) => ipc.invoke("keyring:use", on),
      onOpened: (callback) => subscribe("keyring:opened", callback),
    },
    readUrl: (url, page) => ipc.invoke("get-page-content", url, page),

    browserNavigate: (url) => ipc.invoke("browser-navigate", url),
    browserGetElements: () => ipc.invoke("browser-get-elements"),
    browserClick: (target, options, caller) => ipc.invoke("browser-click", target, options, caller),
    browserSnapshot: (options) => ipc.invoke("browser-snapshot", options),
    browserScreenshot: (options) => ipc.invoke("browser-screenshot", options),
    browserType: (target, text, options, caller) => ipc.invoke("browser-type", target, text, options, caller),
    browserPressKey: (key, options, caller) => ipc.invoke("browser-press-key", key, options, caller),
    browserHover: (target, caller) => ipc.invoke("browser-hover", target, caller),
    browserDrag: (from, to, caller) => ipc.invoke("browser-drag", from, to, caller),
    browserScroll: (options, caller) => ipc.invoke("browser-scroll", options, caller),
    browserSelectOption: (ref, choice, caller) => ipc.invoke("browser-select-option", ref, choice, caller),
    browserWait: (options, caller) => ipc.invoke("browser-wait", options, caller),
    browserHistory: (action) => ipc.invoke("browser-history", action),
    browserTabs: (action, options) => ipc.invoke("browser-tabs", action, options),
    browserDialog: (action, text) => ipc.invoke("browser-dialog", action, text),
    browserTrace: (kind, options) => ipc.invoke("browser-trace", kind, options),
    browserGetText: (options) => ipc.invoke("browser-get-text", options),
    browserClose: () => ipc.invoke("browser-close"),

    createFile: (filename, content, chatId) => ipc.invoke("create-file", filename, content, chatId),
    openFile: (filepath, workspaceId) => ipc.invoke("open-file", filepath, workspaceId ?? ""),
    openCreatedFiles: () => ipc.invoke("open-created-files"),
    listCreatedFiles: () => ipc.invoke("list-created-files"),
    readCreatedFile: (filepath) => ipc.invoke("read-created-file", filepath),
    revealCreatedFile: (filepath) => ipc.invoke("reveal-created-file", filepath),
    deleteCreatedFile: (filepath) => ipc.invoke("delete-created-file", filepath),
    readDocument: (filename, data) => ipc.invoke("read-document", filename, toBase64(data)),
    media: {
      open: (workspaceId, path) => ipc.invoke("media:open", { workspaceId, path }),
      save: (name, source) => ipc.invoke("media:save", { name, source }),
    },
    video: {
      pick: () => ipc.invoke("video:pick"),
      readPicked: (path) => ipc.invoke("video:read-picked", { path }),
      import: (path, name) => ipc.invoke("video:import", { path, name }),
      importFromProject: (project, path) => ipc.invoke("video:import-from-project", { project, path }),
      importBytes: (name, bytes) => ipc.invoke("video:import-bytes", { name, bytes: toBase64(bytes) }),
      keep: (hashes) => ipc.invoke("video:keep", { hashes }),
      importSound: (name, bytes) => ipc.invoke("video:import-bytes", { name, bytes: toBase64(bytes), sound: true }),
      index: (hash) => ipc.invoke("video:index", { hash }),
      indexStatus: (hash) => ipc.invoke("video:index-status", { hash }),
      getIndex: (hash) => ipc.invoke("video:get-index", { hash }),
      select: (hash, start, end, max) => ipc.invoke("video:select", { hash, start, end, max }),
      frame: (hash, timeS, maxSide) => ipc.invoke("video:frame", { hash, timeS, maxSide }),
      frames: (hash, times, options) => ipc.invoke("video:frames", { hash, times, ...options }),
      poster: (video) => ipc.invoke("video:poster", video),
      cancel: (hash) => ipc.invoke("video:cancel", { hash }),
      onIndexProgress: (callback) => subscribe("video-index-progress", callback),
    },

    searchModels: (query) => ipc.invoke("search-models", query),
    orgAvatar: (org) => ipc.invoke("models:org-avatar", org),
    modelSize: (name, tag) => ipc.invoke("model-size", name, tag),
    resolveModelUrl: (reference, options) => ipc.invoke("resolve-model-url", reference, options),

    db: {
      loadChats: () => ipc.invoke("db:load-chats"),
      loadChat: (id, preview = false) => ipc.invoke("db:load-chat", id, preview),
      openNotice: () => ipc.invoke("db:open-notice"),
      setAside: () => ipc.invoke("db:set-aside"),
      saveChat: (session) => ipc.invoke("db:save-chat", session),
      saveMessages: (save) => ipc.invoke("db:save-messages", save),
      deleteChat: (id) => ipc.invoke("db:delete-chat", id),
      deleteChats: (ids) => ipc.invoke("db:delete-chats", ids),
      clearChats: () => ipc.invoke("db:clear-chats"),
      searchChats: (query) => ipc.invoke("db:search-chats", query),
      get: (key) => ipc.invoke("db:get", key),
      set: (key, value) => ipc.invoke("db:set", key, value),
      importSessions: (sessions) => ipc.invoke("db:import", sessions),
      stats: () => ipc.invoke("db:stats"),
    },

    memory: {
      change: (request) => ipc.invoke("memory:change", request),
    },

    files: {
      list: (workspaceId, path) => ipc.invoke("fs:list", workspaceId, path),
      read: (workspaceId, path) => ipc.invoke("fs:read", workspaceId, path),
      readLines: (workspaceId, path, start, count) => ipc.invoke("fs:readLines", workspaceId, path, start, count),
      write: (workspaceId, path, contents, chatId) =>
        ipc.invoke("fs:write", workspaceId, path, contents, chatId),
      saveCopy: (name, text) => ipc.invoke("fs:saveCopy", name, text),
      edit: (workspaceId, path, find, replace, expected, chatId) =>
        ipc.invoke("fs:edit", workspaceId, path, find, replace, expected, chatId),
      move: (workspaceId, from, to, chatId) =>
        ipc.invoke("fs:move", workspaceId, from, to, chatId),
      remove: (workspaceId, path, chatId) =>
        ipc.invoke("fs:delete", workspaceId, path, chatId),
      search: (workspaceId, query) =>
        ipc.invoke("fs:search", workspaceId, query),
      blockedAliases: (paths, blocked, root) => ipc.invoke("fs:blockedAliases", paths, blocked, root),
      blockedInCommand: (paths, blocked, root) => ipc.invoke("fs:blockedInCommand", paths, blocked, root),
      ledOut: (paths, allowed) => ipc.invoke("fs:ledOut", paths, allowed),
      reveal: (workspaceId, path) => ipc.invoke("fs:reveal", workspaceId, path),
      checkpoints: (workspaceId) =>
        ipc.invoke("checkpoint:list", workspaceId),
      revert: (id) => ipc.invoke("checkpoint:revert", id),
      checkpointStatus: (ids) => ipc.invoke("checkpoint:status", ids),
      checkpointsHeld: (ids) => ipc.invoke("checkpoint:held", ids),
      onChanged: (callback) => subscribe("file-changed", callback),
    },

    apiServer: {
      status: () => ipc.invoke("api-server:status"),
      configure: (config) => ipc.invoke("api-server:configure", config),
      regenerateKey: () => ipc.invoke("api-server:regenerate-key"),
      log: () => ipc.invoke("api-server:log"),
      clearLog: () => ipc.invoke("api-server:clear-log"),
      ready: () => ipc.send("api-server:ready"),
      onRequest: (callback) => subscribe("api-server:request", callback),
      onAbort: (callback) => subscribe("api-server:abort", callback),
      onPrepare: (callback) => subscribe("api-server:prepare", callback),
      prepared: (id, model, message) => ipc.send("api-server:prepared", id, model, message ?? ""),
      text: (id, text) => ipc.send("api-server:text", id, text),
      model: (id, model) => ipc.send("api-server:model", id, model),
      done: (id, result) => ipc.send("api-server:done", id, result),
      failed: (id, message) => ipc.send("api-server:failed", id, message),
    },

    metrics: {
      record: (row) => ipc.invoke("metrics:record", row),
      list: (since) => ipc.invoke("metrics:list", since),
      summary: (since, until) => ipc.invoke("metrics:summary", since, until),
      clear: () => ipc.invoke("metrics:clear"),
    },

    pricing: {
      table: () => ipc.invoke("pricing:table"),
      configure: (options) => ipc.invoke("pricing:configure", options),
      refresh: () => ipc.invoke("pricing:refresh"),
      status: () => ipc.invoke("pricing:status"),
      rates: () => ipc.invoke("pricing:rates"),
      onUpdated: (callback) => subscribe("pricing-updated", callback),
    },

    git: {
      status: (workspaceId) => ipc.invoke("git:status", workspaceId),
      diff: (workspaceId, path, staged, untracked, ignoreWhitespace) =>
        ipc.invoke("git:diff", workspaceId, path, staged, untracked, ignoreWhitespace),
      log: (workspaceId, limit, all) => ipc.invoke("git:log", workspaceId, limit, all),
      changes: (workspaceId, query) => ipc.invoke("git:changes", workspaceId, query),
      branches: (workspaceId) => ipc.invoke("git:branches", workspaceId),
      stage: (workspaceId, paths) => ipc.invoke("git:stage", workspaceId, paths),
      unstage: (workspaceId, paths) => ipc.invoke("git:unstage", workspaceId, paths),
      commit: (workspaceId, message) => ipc.invoke("git:commit", workspaceId, message),
      checkout: (workspaceId, branch) => ipc.invoke("git:checkout", workspaceId, branch),
    },

    github: {
      tool: (workspaceId, name, args, approved) => ipc.invoke("github:tool", workspaceId, name, args, approved),
      destination: (workspaceId, name, args) => ipc.invoke("github:destination", workspaceId, name, args),
      pr: (workspaceId) => ipc.invoke("github:pr", workspaceId),
      ciLog: (workspaceId, repo, number) => ipc.invoke("github:ciLog", workspaceId, repo, number),
    },

    worktree: {
      create: (parentId, label, session) => ipc.invoke("worktree:create", parentId, label, session),
      diff: (workspaceId) => ipc.invoke("worktree:diff", workspaceId),
      merge: (workspaceId, mode, message) => ipc.invoke("worktree:merge", workspaceId, mode, message),
      pending: (workspaceId) => ipc.invoke("worktree:pending", workspaceId),
      discard: (workspaceId) => ipc.invoke("worktree:discard", workspaceId),
      lock: (workspaceId, session) => ipc.invoke("worktree:lock", workspaceId, session),
      release: (workspaceId, session) => ipc.invoke("worktree:release", workspaceId, session),
    },

    skills: {
      list: (workspaceId) => ipc.invoke("skills:list", workspaceId),
      read: (workspaceId, id, options) => ipc.invoke("skills:read", workspaceId, id, options),
      setEnabled: (id, enabled) => ipc.invoke("skills:set-enabled", id, enabled),
      diagnose: (skills, bodies, usage) => ipc.invoke("skills:diagnose", skills, bodies, usage),
      forEditing: (id) => ipc.invoke("skills:for-editing", id),
      save: (skill) => ipc.invoke("skills:save", skill),
      openFolder: () => ipc.invoke("skills:open"),
    },
    import: {
      scan: () => ipc.invoke("import:scan"),
      apply: (request) => ipc.invoke("import:apply", request),
    },

    workspaces: {
      list: () => ipc.invoke("workspace:list"),
      save: (workspace) => ipc.invoke("workspace:save", workspace),
      remove: (id) => ipc.invoke("workspace:delete", id),
      pickFolder: () => ipc.invoke("workspace:pick-folder"),
    },

    projectFiles: {
      list: (projectId, windowTokens) => ipc.invoke("project-files:list", projectId, windowTokens),
      add: (projectId, name, base64) => ipc.invoke("project-files:add", projectId, name, base64),
      remove: (projectId, name) => ipc.invoke("project-files:remove", projectId, name),
      turn: (projectId, windowTokens) => ipc.invoke("project-files:turn", projectId, windowTokens),
    },

    library: {
      list: (workspaceId) => ipc.invoke("library:list", workspaceId),
      stats: () => ipc.invoke("library:stats"),
      pickFolder: () => ipc.invoke("library:pick-folder"),
      index: (path, model, workspaceId) =>
        ipc.invoke("library:index", path, model, workspaceId),
      remove: (id) => ipc.invoke("library:remove", id),
      clear: () => ipc.invoke("library:clear"),
      search: (query, limit, model, options) =>
        ipc.invoke("library:search", query, limit, model, options),
      onProgress: (callback) => subscribe("library-progress", callback),
      stack: () => ipc.invoke("library:stack"),
      setStack: (settings, keys, model) => ipc.invoke("library:set-stack", settings, keys, model),
      passage: (id) => ipc.invoke("library:passage", id),
      open: (id) => ipc.invoke("library:open", id),
    },
    research: {
      list: (workspaceId) => ipc.invoke("research:list", workspaceId),
      get: (id) => ipc.invoke("research:get", id),
      save: (run) => ipc.invoke("research:save", run),
      remove: (id) => ipc.invoke("research:remove", id),
      search: (query, options) => ipc.invoke("research:search", query, options),
      resumable: (workspaceId) => ipc.invoke("research:resumable", workspaceId),
      onRunUpdated: (callback) => subscribe("research:run-updated", callback),
      session: {
        ready: () => ipc.invoke("research:session:ready"),
        start: (options) => ipc.invoke("research:session:start", options),
        approve: (runId, plan) => ipc.invoke("research:session:approve", runId, plan),
        resume: (runId) => ipc.invoke("research:session:resume", runId),
        spend: (runId) => ipc.invoke("research:session:spend", runId),
        repeatSearch: (runId, query, kind) => ipc.invoke("research:session:repeat-search", runId, query, kind),
        recordSearch: (runId, query, kind, urls) =>
          ipc.invoke("research:session:record-search", runId, query, kind, urls),
        recordReading: (runId, url) => ipc.invoke("research:session:record-reading", runId, url),
        recordRead: (runId, page) => ipc.invoke("research:session:record-read", runId, page),
        addNote: (runId, args) => ipc.invoke("research:session:add-note", runId, args),
        recordContradiction: (runId, firstNote, secondNote, summary) =>
          ipc.invoke("research:session:contradiction", runId, firstNote, secondNote, summary),
        searchNotes: (runId, query) => ipc.invoke("research:session:search-notes", runId, query),
        nudge: (runId) => ipc.invoke("research:session:nudge", runId),
        finish: (runId) => ipc.invoke("research:session:finish", runId),
        complete: (runId, report, reportRef) => ipc.invoke("research:session:complete", runId, report, reportRef),
        stop: (runId) => ipc.invoke("research:session:stop", runId),
        cancel: (runId) => ipc.invoke("research:session:cancel", runId),
        detach: (runId) => ipc.invoke("research:session:detach", runId),
        prepareWire: (runId, wire) => ipc.invoke("research:session:prepare-wire", runId, wire),
      },
    },

    chats: {
      folder: (chatId, open) => ipc.invoke("chats:folder", chatId, open === true),
      patchMeta: (chatId, patch) => ipc.invoke("chats:patch-meta", chatId, patch),
      create: (chat) => ipc.invoke("chats:create", chat),
      fork: (request) => ipc.invoke("chats:fork", request),
      appendMessage: (request) => ipc.invoke("chats:append-message", request),
      dismissNotice: (chatId, messageId) => ipc.invoke("chats:dismiss-notice", chatId, messageId),
      loadQueues: () => ipc.invoke("chats:queues-load"),
      importQueues: (queues) => ipc.invoke("chats:queues-import", queues),
      loadDraftFiles: (draft) => ipc.invoke("chats:draft-files-load", draft),
      saveDraftFiles: (draft, files) => ipc.invoke("chats:draft-files-save", draft, files),
      onState: (callback) => subscribe("chats:state", callback),
    },
    hooks: {
      run: (workspaceId, runId, command, options) =>
        ipc.invoke("hooks:run", workspaceId, runId, command, options),
      cancel: (runId) => ipc.invoke("hooks:cancel", runId),
    },
    sandbox: {
      status: (options) => ipc.invoke("sandbox:status", options),
      image: () => ipc.invoke("sandbox:image"),
      install: (tier) => (tier ? ipc.invoke("sandbox:install", tier) : ipc.invoke("sandbox:install")),
      onProgress: (callback) => subscribe("sandbox:progress", callback),
      setTier: (tier) => ipc.invoke("sandbox:setTier", tier),
      cancelInstall: () => ipc.invoke("sandbox:cancelInstall"),
      remove: () => ipc.invoke("sandbox:remove"),
      storage: () => ipc.invoke("sandbox:storage"),
      installWsl: () => ipc.invoke("sandbox:installWsl"),
      prepare: (workspaceId, options) => ipc.invoke("sandbox:prepare", workspaceId, options),
      gitNotice: (workspaceId, options) => ipc.invoke("sandbox:gitNotice", workspaceId, options),
      backend: () => ipc.invoke("sandbox:backend"),
      setBackend: (choice) => ipc.invoke("sandbox:setBackend", choice),
      pullDocker: () => ipc.invoke("sandbox:pullDocker"),
    },
    commands: {
      run: (workspaceId, runId, command, options) =>
        ipc.invoke("commands:run", workspaceId, runId, command, options),
      cancel: (runId) => ipc.invoke("commands:cancel", runId),
      detach: (runId) => ipc.invoke("commands:detach", runId),
      resetState: (chatId) => ipc.invoke("commands:resetState", chatId),
      folder: (chatId) => ipc.invoke("commands:folder", chatId),
      onOutput: (callback) => subscribe("commands:output", callback),
      onBlockStart: (callback) => subscribe("commands:blockStart", callback),
      onBlockEnd: (callback) => subscribe("commands:blockEnd", callback),
    },

    tasks: {
      list: (chatId) => ipc.invoke("tasks:list", chatId),
      output: (chatId, id, options) => ipc.invoke("tasks:output", chatId, id, options),
      wait: (chatId, id, options) => ipc.invoke("tasks:wait", chatId, id, options),
      abortWait: (waitId) => ipc.invoke("tasks:abortWait", waitId),
      stop: (chatId, id) => ipc.invoke("tasks:stop", chatId, id),
      write: (chatId, id, data) => ipc.invoke("tasks:write", chatId, id, data),
      input: (chatId, id, data) => ipc.send("tasks:input", chatId, id, data),
      resize: (uid, cols, rows) => ipc.invoke("tasks:resize", uid, cols, rows),
      snapshot: (uid) => ipc.invoke("tasks:snapshot", uid),
      takeInbox: (chatId) => ipc.invoke("tasks:takeInbox", chatId),
      hasRunning: (chatId) => ipc.invoke("tasks:hasRunning", chatId),
      forget: (chatId) => ipc.invoke("tasks:forget", chatId),
      onEvent: (callback) => subscribe("tasks:event", callback),
    },

    shell: {
      list: () => ipc.invoke("shell:list"),
      open: (workspaceId, options) => ipc.invoke("shell:open", workspaceId, options),
      write: (id, data) => ipc.send("shell:write", id, data),
      resize: (id, cols, rows) => ipc.invoke("shell:resize", id, cols, rows),
      close: (id) => ipc.invoke("shell:close", id),
      busy: () => ipc.invoke("shell:busy"),
      onData: (callback) => subscribe("shell:data", callback),
      onExit: (callback) => subscribe("shell:exit", callback),
    },

    runner: {
      probe: () => ipc.invoke("runner:probe"),
    },

    updater: {
      state: () => ipc.invoke("updater:state"),
      check: (options) => ipc.invoke("updater:check", options),
      install: () => ipc.invoke("updater:install"),
      installEngine: () => ipc.invoke("updater:install-engine"),
      onState: (callback) => subscribe("updater-state", callback),
    },

    startup: {
      ready: () => ipc.invoke("splash:main-ready"),
    },

    browserBar: {
      action: (name, value) =>
        ipc.invoke("browser-bar-action", name, value),
      setMenuOpen: (open) => ipc.invoke("browser-bar-menu", open),
      setAdblock: (enabled) =>
        ipc.invoke("browser-bar-set-adblock", enabled),
      onState: (callback) => subscribe("browser-bar-state", callback),
    },

    // The Browser pane's page is a native view main lays over the pane. The renderer only says where
    // the pane is and whether it shows; the rectangle goes across as four numbers and nothing else.
    browserPane: {
      setBounds: (rect) =>
        ipc.invoke(
          "browser-pane:bounds",
          { x: Number(rect?.x), y: Number(rect?.y), width: Number(rect?.width), height: Number(rect?.height) },
          nextPaneTurn(),
        ),
      setVisible: (visible) => ipc.invoke("browser-pane:visible", Boolean(visible), nextPaneTurn()),
      closed: () => ipc.invoke("browser-pane:closed"),
      onOpen: (callback) => subscribe("browser-pane-open", callback),
      tabs: (action, options) =>
        ipc.invoke("browser-pane:tab", String(action), { index: options?.index === undefined ? undefined : Number(options.index) }),
      onTabs: (callback) => subscribe("browser-pane-tabs", callback),
    },

    // The agent drives the Browser pane. The renderer hears which step it is on and can pause, take over or stop it.
    browserAgent: {
      stop: () => ipc.invoke("browser-agent:stop"),
      stopStep: (stepId) => ipc.invoke("browser-agent:stop-step", String(stepId)),
      release: () => ipc.invoke("browser-agent:release"),
      pause: () => ipc.invoke("browser-agent:pause"),
      resume: () => ipc.invoke("browser-agent:resume"),
      takeOver: () => ipc.invoke("browser-agent:take-over"),
      sendInput: (input) => ipc.invoke("browser-agent:input", input),
      onState: (callback) => subscribe("browser-agent-state", callback),
      onConsent: (callback) => subscribe("browser-consent", callback),
      answerConsent: (id, choice) => ipc.invoke("browser-consent:answer", String(id), String(choice)),
    },

    // The pinned Chrome for Testing the agent's browser tools run in on macOS and Linux.
    browserDriver: {
      status: () => ipc.invoke("browser-driver:status"),
      install: () => ipc.invoke("browser-driver:install"),
      cancel: () => ipc.invoke("browser-driver:cancel"),
      remove: () => ipc.invoke("browser-driver:remove"),
      onProgress: (callback) => subscribe("browser-driver:progress", callback),
      onStatus: (callback) => subscribe("browser-driver:status", callback),
    },

    recipes: {
      open: () => ipc.invoke("recipe:open"),
      parse: (text) => ipc.invoke("recipe:parse", text),
      render: (recipe, values) => ipc.invoke("recipe:render", recipe, values),
      export: (request) => ipc.invoke("recipe:export", request),
    },
    mcp: {
      catalogue: () => ipc.invoke("mcp:catalogue"),
      config: () => ipc.invoke("mcp:config"),
      save: (id, entry) => ipc.invoke("mcp:save", id, entry),
      forget: (id, anyway) => ipc.invoke("mcp:forget", id, anyway),
      start: (id) => ipc.invoke("mcp:start", id),
      reach: (id) => ipc.invoke("mcp:reach", id),
      stop: (id) => ipc.invoke("mcp:stop", id),
      running: () => ipc.invoke("mcp:running"),
      startEnabled: () => ipc.invoke("mcp:start-enabled"),
      enabled: () => ipc.invoke("mcp:enabled"),
      setEnabled: (id, enabled) => ipc.invoke("mcp:set-enabled", id, enabled),
      search: (query) => ipc.invoke("registry:search", query),
      signIn: (id) => ipc.invoke("mcp:sign-in", id),
      signOut: (id) => ipc.invoke("mcp:sign-out", id),
      call: (serverId, toolName, args, correlationId) =>
        ipc.invoke("mcp:call", serverId, toolName, args, correlationId),
      onState: (callback) => subscribe("mcp-state", callback),
    },

    widgets: {
      stage: (html, nonce) => ipc.invoke("widget:stage", html, nonce),
      release: (token) => ipc.invoke("widget:release", token),
    },

    gguf: {
      status: () => ipc.invoke("gguf:status"),
      setupEngine: () => ipc.invoke("gguf:setup-engine"),
      start: (options) => ipc.invoke("gguf:start", options),
      stop: () => ipc.invoke("gguf:stop"),
      listModels: () => ipc.invoke("gguf:models"),
      listUnfinished: () => ipc.invoke("gguf:unfinished"),
      removeUnfinished: (filename) => ipc.invoke("gguf:remove-unfinished", filename),
      deleteModel: (filename) => ipc.invoke("gguf:delete", filename),
      downloadModel: (options) => ipc.invoke("gguf:download", options),
      installModel: (filenames) => ipc.invoke("gguf:install", filenames),
      cancelDownload: (filename) => ipc.invoke("gguf:cancel-download", filename),
      onProgress: (callback) => subscribe("gguf:progress", callback),
      onStage: (callback) => subscribe("gguf:stage", callback),
    },

    sd: {
      status: () => ipc.invoke("sd:status"),
      configure: (options) => ipc.invoke("sd:configure", options),
      setupEngine: () => ipc.invoke("sd:setup-engine"),
      downloadRepo: (reference) => ipc.invoke("sd:download-repo", reference),
      cancelDownload: (id) => ipc.invoke("sd:cancel-download", id),
      deleteModel: (id) => ipc.invoke("sd:delete-model", id),
      unusedParts: () => ipc.invoke("sd:unused-parts"),
      removeUnusedParts: (filenames) => ipc.invoke("sd:remove-unused-parts", filenames),
      generate: (request) => ipc.invoke("sd:generate", request),
      cancel: (requestId) => ipc.invoke("sd:cancel", requestId),
      stop: () => ipc.invoke("sd:stop"),
      onProgress: (callback) => subscribe("sd:progress", callback),
    },

    cli: {
      status: () => ipc.invoke("cli:status"),
      install: () => ipc.invoke("cli:install"),
      remove: () => ipc.invoke("cli:remove"),
    },
    modelLocation: {
      state: () => ipc.invoke("models:location"),
      set: (path) => ipc.invoke("models:set-location", path),
      pick: () => ipc.invoke("models:pick-location"),
    },
    onboarding: {
      state: () => ipc.invoke("onboarding:state"),
      start: () => ipc.invoke("onboarding:start"),
      complete: (path) => ipc.invoke("onboarding:complete", path),
      reset: () => ipc.invoke("onboarding:reset"),
    },

    // A key crosses once, into main's keystore: nothing here can read one back.
    tts: {
      providers: () => ipc.invoke("tts:providers"),
      grantConsent: (provider) => ipc.invoke("tts:consent-grant", provider),
      revokeConsent: (provider) => ipc.invoke("tts:consent-revoke", provider),
      speak: (turnId, request) => ipc.invoke("tts:speak", turnId, request),
      cancel: (turnId) => ipc.invoke("tts:cancel", turnId),
      onFrames: (callback) => subscribe("tts:frames", callback),
    },
    // The local voice stack: hearing and speech both run in Rust, on the CPU, with nothing sent anywhere.
    voice: {
      status: () => ipc.invoke("voice:status"),
      download: () => ipc.invoke("voice:download"),
      cancelDownload: () => ipc.invoke("voice:cancel-download"),
      open: (options) => ipc.invoke("voice:open", options ?? {}),
      close: () => ipc.invoke("voice:close"),
      feed: (payload) => ipc.invoke("voice:feed", payload),
      commit: () => ipc.invoke("voice:commit"),
      resetHearing: () => ipc.invoke("voice:reset-hearing"),
      speakStart: (payload) => ipc.invoke("voice:speak-start", payload),
      speakPush: (payload) => ipc.invoke("voice:speak-push", payload),
      speakFlush: (payload) => ipc.invoke("voice:speak-flush", payload),
      speakStop: (payload) => ipc.invoke("voice:speak-stop", payload),
      playbackProgress: (payload) => ipc.send("voice:playback-progress", payload),
      voices: () => ipc.invoke("voice:voices"),
      setVoice: (name) => ipc.invoke("voice:set-voice", name),
      preview: (payload) => ipc.invoke("voice:preview", payload),
      onDownloadProgress: (callback) => subscribe("voice:download-progress", callback),
      onBargeIn: (callback) => subscribe("voice:barge-in", callback),
      onUtterance: (callback) => subscribe("voice:utterance", callback),
      onHearingState: (callback) => subscribe("voice:hearing-state", callback),
      onTtsFrames: (callback) => subscribe("voice:tts-frames", callback),
      onTtsDone: (callback) => subscribe("voice:tts-done", callback),
      onEngineFailed: (callback) => subscribe("voice:engine-failed", callback),
    },
    // Cloud image models. The key stays in main; the picture comes back as a PNG data URL.
    images: {
      cloudModels: () => ipc.invoke("images:cloud-models"),
      cloudGenerate: (request) => ipc.invoke("images:cloud-generate", request),
    },
    providers: {
      catalog: () => ipc.invoke("providers:catalog"),
      list: () => ipc.invoke("providers:list"),
      add: (input) => ipc.invoke("providers:add", input),
      update: (id, patch) => ipc.invoke("providers:update", id, patch),
      remove: (id, anyway) => ipc.invoke("providers:remove", id, anyway),
      setKey: (id, apiKey) => ipc.invoke("providers:set-key", id, apiKey),
      addKey: (id, label, apiKey) => ipc.invoke("providers:add-key", id, label, apiKey),
      removeKey: (id, slot) => ipc.invoke("providers:remove-key", id, slot),
      test: (id) => ipc.invoke("providers:test", id),
      models: (id, options) => ipc.invoke("providers:models", id, options),
      refresh: () => ipc.invoke("providers:refresh"),
      hosts: (id) => ipc.invoke("providers:hosts", id),
      levelPicked: (model, level) => ipc.invoke("providers:level-picked", model, level),
      scan: () => ipc.invoke("providers:scan"),
      accountSignIn: (id) => ipc.invoke("providers:account-sign-in", id),
      accountCancel: (id) => ipc.invoke("providers:account-cancel", id),
      accountSubmitCode: (id, code) => ipc.invoke("providers:account-submit-code", id, code),
      accountSignOut: (id) => ipc.invoke("providers:account-sign-out", id),
      accountStatus: (id) => ipc.invoke("providers:account-status", id),
      accountLimits: (id) => ipc.invoke("providers:account-limits", id),
      onAccountProgress: (callback) => subscribe("providers:account-progress", callback),
      onModelsChanged: (callback) => subscribe("providers:models-changed", callback),
      onScanProgress: (callback) => subscribe("providers:scan-progress", callback),
    },

    appInfo: () => ipc.invoke("app:version"),
    openLink: (url) => ipc.invoke("app:open-link", url),
    openLogs: () => ipc.invoke("logs:open"),
    readLogs: (target, bytes) => ipc.invoke("logs:tail", target, bytes),
    scrubLogs: (text) => ipc.invoke("logs:scrub", text),
    getLogLevel: () => ipc.invoke("logs:get-level"),
    setLogLevel: (options) => ipc.invoke("logs:set-level", options),
    diagnostics: {
      preview: (choices) => ipc.invoke("diagnostics:preview", choices),
      export: (choices) => ipc.invoke("diagnostics:export", choices),
      crashNotice: () => ipc.invoke("diagnostics:crash-notice"),
    },
    exportChat: (request) => ipc.invoke("chat:export", request),
    exportSession: (request) => ipc.invoke("chat:export-session", request),
    sessionJson: (request) => ipc.invoke("chat:session-json", request),
    importSession: (request) => ipc.invoke("chat:import-session", request),
    logEntry: (entry) => ipc.send("logs:write", entry),
    logBatch: (entries) => ipc.send("logs:batch", entries),

    onDownloadProgress: (callback) => subscribe("download-progress", callback),
    onBootModel: (callback) => {
      if (bootModel) callback(bootModel);
      return subscribe("boot-model", callback);
    },
    onBootOpen: (callback) => subscribe("boot-open", callback),
    // Only the one page the splash can hand over to; anything else is dropped here.
    bootFinished: (model, open) => ipc.send("boot-finished", model, open === "providers" ? "providers" : undefined),
    quitApp: () => ipc.send("quit-app"),
    onWindowClosed: (callback) => subscribe("window-closed", callback),
    onBeforeQuit: (handler) => {
      beforeQuit.add(handler);
      return () => {
        beforeQuit.delete(handler);
      };
    },
    saveAll,
    onReloadKey: (callback) => subscribe("app:reload-key", callback),
    pageZoom: () => ipc.invoke("window:page-zoom"),
  };
}
