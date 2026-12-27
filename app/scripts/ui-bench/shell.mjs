/** Runs inside the page before the app does. Playwright sends its source over, so it can only use what it declares. */
export function installFakeShell() {
  const store = new Map();
  const callbacks = new Map();
  const staged = new Map();
  let nextCallback = 1;
  let ipcBytes = 0;
  let commits = 0;
  let activeStreams = 0;
  let frames = [];
  let longTasks = [];
  let typing = [];
  let resetAt = 0;
  let lastFrame = 0;
  let measuring = true;

  localStorage.setItem("draggy_settings", JSON.stringify({ modelName: "@bench/bench-model", language: "en", compactLimit: 900_000 }));
  localStorage.setItem("draggy_star_notice", "1");

  const model = { id: "bench-model", ref: "@bench/bench-model", name: "Bench", contextLength: 1_000_000, maxOutputTokens: 100_000, capabilities: ["tools"], cloud: true, pinned: true, noise: false, override: null };
  const provider = { id: "bench", type: "openai-compatible", label: "Bench", name: "Bench", kind: "cloud", protocol: "openai", baseUrl: "http://localhost", enabled: true, pinnedModels: ["bench-model"], promptProfile: null, modelOverrides: {}, hasKey: true, keyHint: "", needsKey: false, newModels: [] };

  const realFetch = window.fetch.bind(window);
  const stored = async (name) => (await realFetch(`/__bench/${name}`)).json();

  const answers = {
    "db:load-chats": async () => ({ success: true, chats: await stored("chats") }),
    "db:load-chat-summaries": async () => ({ success: true, chats: (await stored("chats")).map((chat) => ({ ...chat, messages: [] })) }),
    "db:load-chat": async ([id, preview]) => ({ success: true, ...(await stored(`chats/${id}${preview ? "?preview" : ""}`)) }),
    "db:open-notice": () => null,
    "db:get": ([key]) => ({ success: true, value: store.get(key) ?? null }),
    "db:set": ([key, value]) => {
      store.set(key, value);
      return { success: true };
    },
    "db:save-chat": () => ({ success: true }),
    "db:save-messages": () => ({ success: true }),
    "providers:list": () => [provider],
    "providers:models": () => ({ success: true, models: [model] }),
    "app:version": () => "0.0.0",
    "onboarding:state": () => ({ complete: true, completed: true }),
  };

  async function answer(channel, args) {
    const reply = answers[channel];
    if (reply) return reply(args);
    // The app treats a failed call as a missing feature, which is safer than an answer of the wrong shape.
    throw new Error(`The benchmark has no ${channel}`);
  }

  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { windowLabel: "main", label: "main" } },
    transformCallback(callback) {
      callbacks.set(nextCallback, callback);
      return nextCallback++;
    },
    unregisterCallback: (id) => callbacks.delete(id),
    convertFileSrc: (file) => file,
    async invoke(command, payload) {
      ipcBytes += JSON.stringify(payload ?? null).length;
      if (command === "ipc_stage") {
        const parts = staged.get(payload.id) ?? [];
        parts[payload.index] = payload.chunk;
        staged.set(payload.id, parts);
        return null;
      }
      if (command === "ipc_invoke") {
        const parts = payload.stagedId && staged.get(payload.stagedId);
        staged.delete(payload.stagedId);
        return answer(payload.channel, parts ? JSON.parse(parts.join("")) : payload.args);
      }
      if (command === "gateway_info") return { url: `${location.origin}/__gateway`, token: "bench" };
      return command === "plugin:event|listen" ? payload.handler : null;
    },
  };

  window.fetch = async (input, init) => {
    const response = await realFetch(input, init);
    if (!String(input).endsWith("/__gateway/chat")) return response;
    activeStreams += 1;
    const ended = () => {
      activeStreams -= 1;
    };
    // The reader cancels once it has the last event, so either one can end the stream.
    const counted = response.body.pipeThrough(new TransformStream({ flush: ended, cancel: ended }));
    return new Response(counted, { status: response.status, headers: response.headers });
  };

  window.__REACT_DEVTOOLS_GLOBAL_HOOK__ = {
    supportsFiber: true,
    renderers: new Map(),
    inject: () => 1,
    onCommitFiberRoot: () => {
      commits += 1;
    },
    onCommitFiberUnmount: () => {},
    onPostCommitFiberRoot: () => {},
    checkDCE: () => {},
  };

  const frame = (now) => {
    if (!measuring) {
      lastFrame = 0;
      return;
    }
    if (lastFrame) frames.push(now - lastFrame);
    lastFrame = now;
    requestAnimationFrame(frame);
  };
  requestAnimationFrame(frame);
  new PerformanceObserver((list) => longTasks.push(...list.getEntries().map((entry) => entry.duration))).observe({ type: "longtask", buffered: true });
  new PerformanceObserver((list) => {
    for (const entry of list.getEntries()) if (entry.name === "keydown" && entry.startTime >= resetAt) typing.push(entry.duration);
  }).observe({ type: "event", durationThreshold: 16 });

  /** A key press that takes longer to show is slow. The browser reports in steps of 8 ms, so the next one is 32. */
  const SLOW_PRESS_MS = 24;
  const p95 = (values) => [...values].sort((a, b) => a - b)[Math.floor(values.length * 0.95)] ?? 0;
  window.__bench = {
    /** The frame counter itself keeps the page busy, so an idle measurement turns it off. */
    reset(countFrames = true) {
      if (countFrames && !measuring) requestAnimationFrame(frame);
      measuring = countFrames;
      resetAt = performance.now();
      frames = [];
      longTasks = [];
      typing = [];
      commits = 0;
      ipcBytes = 0;
    },
    streaming: () => activeStreams > 0,
    read: () => ({
      frameP95: p95(frames),
      longestTask: Math.max(0, ...longTasks),
      longTaskTotal: longTasks.reduce((sum, duration) => sum + duration, 0),
      slowPresses: typing.filter((duration) => duration > SLOW_PRESS_MS).length,
      commits,
      ipcBytes,
    }),
  };
}
