// The page a paired device opens. It pairs, keeps the encrypted link to the app and loads the interface, which the app
// sends over that link. The QR code's link carries the pairing offer after the #, which never reaches the relay.

import { CONNECT_TAG, PAIR_TAG, fromBase64, initiate, keyPair, newKeyPair, toBase64 } from "./noise.js";

const STORE = "draggy-remote";
const CACHE = "draggy-remote-ui";
/** The newest protocol this page speaks, as `PROTOCOL` in core/crates/remote/src/message.rs. */
const PROTOCOL = 1;
/** Bytes of content in one piece: a Noise message less its tag and the flag byte. */
const PIECE = 65_518;
const MORE = 1;
const BINARY = 2;
const CALL_TIMEOUT = 60_000;
/** How long a link that slept in the background has to answer before it is dialled again. */
const WAKE_TIMEOUT = 4_000;
const encoder = new TextEncoder();
const decoder = new TextDecoder();

const TEXT = {
  en: {
    connecting: "Connecting to your PC",
    loading: "Loading Draggy from your PC",
    offline: "Draggy isn't running on your PC",
    offlineHint: "Open it there. This page connects by itself.",
    unreachable: "Can't reach the relay",
    unreachableHint: "Check your connection. Retrying.",
    unpaired: "Connect to your PC",
    unpairedHint: "In Draggy on your PC, open Settings, then Remote access, and scan the code shown there.",
    refused: "This device isn't paired any more",
    refusedHint: "Scan a new code in Draggy on your PC: Settings, then Remote access.",
    outdated: "Update Draggy on your PC",
    outdatedHint: "The version there is too old for this page.",
    stale: "Reload this page",
    staleHint: "Draggy on your PC is newer than this page.",
    elsewhere: "Draggy is open in another tab",
    elsewhereHint: "Only one tab at a time can use the connection.",
    here: "Use it here",
    broken: "The interface didn't load",
    reload: "Reload",
  },
  fr: {
    connecting: "Connexion à votre PC",
    loading: "Chargement de Draggy depuis votre PC",
    offline: "Draggy n'est pas ouvert sur votre PC",
    offlineHint: "Ouvrez-le sur le PC. Cette page se connecte toute seule.",
    unreachable: "Le relais est injoignable",
    unreachableHint: "Vérifiez votre connexion. Nouvel essai en cours.",
    unpaired: "Connectez-vous à votre PC",
    unpairedHint: "Dans Draggy sur votre PC, ouvrez Paramètres, puis Accès à distance, et scannez le code affiché.",
    refused: "Cet appareil n'est plus associé",
    refusedHint: "Scannez un nouveau code dans Draggy sur votre PC : Paramètres, puis Accès à distance.",
    outdated: "Mettez Draggy à jour sur votre PC",
    outdatedHint: "Sa version est trop ancienne pour cette page.",
    stale: "Rechargez cette page",
    staleHint: "Draggy sur votre PC est plus récent que cette page.",
    elsewhere: "Draggy est ouvert dans un autre onglet",
    elsewhereHint: "Un seul onglet à la fois peut utiliser la connexion.",
    here: "Utiliser ici",
    broken: "L'interface ne s'est pas chargée",
    reload: "Recharger",
  },
  es: {
    connecting: "Conectando con tu PC",
    loading: "Cargando Draggy desde tu PC",
    offline: "Draggy no está abierto en tu PC",
    offlineHint: "Ábrelo allí. Esta página se conecta sola.",
    unreachable: "No se puede acceder al relé",
    unreachableHint: "Comprueba tu conexión. Reintentando.",
    unpaired: "Conéctate a tu PC",
    unpairedHint: "En Draggy en tu PC, abre Ajustes, luego Acceso remoto, y escanea el código que aparece.",
    refused: "Este dispositivo ya no está vinculado",
    refusedHint: "Escanea un código nuevo en Draggy en tu PC: Ajustes, luego Acceso remoto.",
    outdated: "Actualiza Draggy en tu PC",
    outdatedHint: "Su versión es demasiado antigua para esta página.",
    stale: "Recarga esta página",
    staleHint: "Draggy en tu PC es más reciente que esta página.",
    elsewhere: "Draggy está abierto en otra pestaña",
    elsewhereHint: "Solo una pestaña a la vez puede usar la conexión.",
    here: "Usar aquí",
    broken: "La interfaz no se ha cargado",
    reload: "Recargar",
  },
  ru: {
    connecting: "Подключение к компьютеру",
    loading: "Загрузка Draggy с компьютера",
    offline: "Draggy не запущен на компьютере",
    offlineHint: "Откройте его там. Страница подключится сама.",
    unreachable: "Нет связи с ретранслятором",
    unreachableHint: "Проверьте подключение. Повторяем попытку.",
    unpaired: "Подключитесь к компьютеру",
    unpairedHint: "В Draggy на компьютере откройте «Настройки», затем «Удалённый доступ» и отсканируйте код.",
    refused: "Это устройство больше не привязано",
    refusedHint: "Отсканируйте новый код в Draggy на компьютере: «Настройки», затем «Удалённый доступ».",
    outdated: "Обновите Draggy на компьютере",
    outdatedHint: "Его версия слишком старая для этой страницы.",
    stale: "Перезагрузите страницу",
    staleHint: "Draggy на компьютере новее этой страницы.",
    elsewhere: "Draggy открыт в другой вкладке",
    elsewhereHint: "Подключением может пользоваться только одна вкладка.",
    here: "Использовать здесь",
    broken: "Интерфейс не загрузился",
    reload: "Перезагрузить",
  },
};

/** The JSON for one message to the app. Each shape is in shared/fixtures/remote/messages.json. */
export function interfaceMessage(have) {
  return JSON.stringify({ t: "ui", have });
}

export function callMessage(id, name, args) {
  return JSON.stringify(args === undefined ? { t: "call", id, name } : { t: "call", id, name, args });
}

/** Cuts a message into the pieces to seal, in order. */
export function piecesOf(bytes, binary = false) {
  const pieces = [];
  for (let start = 0; start === 0 || start < bytes.length; start += PIECE) {
    const content = bytes.subarray(start, start + PIECE);
    const piece = new Uint8Array(content.length + 1);
    piece[0] = (start + PIECE < bytes.length ? MORE : 0) | (binary ? BINARY : 0);
    piece.set(content, 1);
    pieces.push(piece);
  }
  return pieces;
}

/** Joins pieces back into messages: `push` gives null until one is whole. */
export function joiner() {
  let parts = [];
  let size = 0;
  return {
    get size() {
      return size;
    },
    push(piece) {
      parts.push(piece.subarray(1));
      size += piece.length - 1;
      if (piece[0] & MORE) return null;
      const bytes = new Uint8Array(size);
      let at = 0;
      for (const part of parts) {
        bytes.set(part, at);
        at += part.length;
      }
      parts = [];
      size = 0;
      return { bytes, binary: Boolean(piece[0] & BINARY) };
    },
  };
}

/** The keys a pairing starts with, and what this device keeps to connect with them again. */
export async function newDevice({ relay, room, key }) {
  const local = await newKeyPair();
  return { local, saved: { relay, room, key, private: toBase64(local.raw) } };
}

/** Reads the offer after the # in the QR code's link, or null. */
export function readOffer(hash) {
  const text = hash.replace(/^#/, "");
  if (!text) return null;
  try {
    const offer = JSON.parse(decoder.decode(fromBase64(text)));
    if (offer.v !== 1 || !/^wss?:\/\//.test(offer.relay)) return null;
    for (const field of ["room", "key", "secret"]) if (typeof offer[field] !== "string") return null;
    return offer;
  } catch {
    return null;
  }
}

/** The device socket's address for a relay and a room. */
export function deviceUrl(relay, room) {
  return `${relay.replace(/\/+$/, "")}/device/${room}`;
}

function loadSaved() {
  try {
    const saved = JSON.parse(localStorage.getItem(STORE) ?? "null");
    return saved && saved.relay && saved.room && saved.key && saved.private ? saved : null;
  } catch {
    return null;
  }
}

function deviceName() {
  const agent = navigator.userAgent;
  if (/iPhone/.test(agent)) return "iPhone";
  // An iPad asks for desktop pages, so it calls itself a Mac. No Mac has a touch screen.
  if (/iPad/.test(agent) || (/Mac/.test(agent) && navigator.maxTouchPoints > 1)) return "iPad";
  if (/Android/.test(agent)) return "Android device";
  if (/Mac/.test(agent)) return "Mac";
  if (/Windows/.test(agent)) return "Windows PC";
  if (/Linux/.test(agent)) return "Linux PC";
  return "Device";
}

async function hashOf(bytes) {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

const cacheKey = () => new URL("/interface", location.href).href;

/** The interface kept from the last visit and its hash, or null. Storage can be off, and then every visit downloads. */
async function cachedInterface() {
  try {
    const found = await (await caches.open(CACHE)).match(cacheKey());
    if (!found) return null;
    const bytes = new Uint8Array(await found.arrayBuffer());
    return { bytes, hash: await hashOf(bytes) };
  } catch {
    return null;
  }
}

async function keepInterface(bytes) {
  try {
    await (await caches.open(CACHE)).put(cacheKey(), new Response(bytes));
  } catch {
    // The next visit downloads it again.
  }
}

async function loadInterface(bytes) {
  const unpacked = new Response(new Blob([bytes]).stream().pipeThrough(new DecompressionStream("gzip")));
  const url = URL.createObjectURL(new Blob([await unpacked.arrayBuffer()], { type: "text/javascript" }));
  try {
    return await import(url);
  } finally {
    URL.revokeObjectURL(url);
  }
}

/** One dialled socket: the handshake, then sealed pieces in order both ways. */
function openLink({ saved, offer, local, onReady, onMessage, onProgress, onClose }) {
  const socket = new WebSocket(deviceUrl(saved.relay, saved.room));
  socket.binaryType = "arraybuffer";
  const incoming = joiner();
  let transport = null;
  let dialing = null;
  let reading = Promise.resolve();
  let writing = Promise.resolve();
  let ended = false;
  const end = (reason) => {
    if (ended) return;
    ended = true;
    socket.close();
    onClose({ reason, ready: Boolean(transport) });
  };

  /** Runs one step after the others. What was still queued when the link ended is dropped. */
  const step = (work) => {
    reading = reading
      .then(() => (ended ? undefined : work()))
      .catch((error) => {
        console.error(error);
        end("broken");
      });
  };

  socket.onopen = () => {
    step(async () => {
      dialing = await initiate({
        local,
        app: fromBase64(saved.key),
        room: fromBase64(saved.room),
        secret: offer ? fromBase64(offer.secret) : null,
        payload: encoder.encode(offer ? JSON.stringify({ name: deviceName() }) : "{}"),
      });
      socket.send(dialing.frame);
    });
  };
  socket.onmessage = (event) => {
    step(async () => {
      const bytes = new Uint8Array(event.data);
      if (!transport) {
        const answer = await dialing.finish(bytes);
        if (ended) return;
        transport = answer.transport;
        onReady(JSON.parse(decoder.decode(answer.payload)));
        return;
      }
      const piece = await transport.open(bytes);
      if (ended) return;
      const whole = incoming.push(piece);
      if (whole) await onMessage(whole);
      else onProgress(incoming.size);
    });
  };
  socket.onclose = (event) => reading.finally(() => end(event.reason || "lost"));
  return {
    end,
    send(text) {
      writing = writing
        .then(async () => {
          for (const piece of piecesOf(encoder.encode(text))) socket.send(await transport.seal(piece));
        })
        .catch(() => end("broken"));
    },
  };
}

/** Runs the page: the splash until the interface mounts, then the link behind it. */
async function start(root) {
  const language = (navigator.languages ?? [navigator.language]).map((tag) => tag.slice(0, 2)).find((tag) => TEXT[tag]);
  const text = TEXT[language] ?? TEXT.en;
  document.documentElement.lang = language ?? "en";
  const offer = readOffer(location.hash);
  // The offer works once and holds a secret, so it leaves the address bar and the history at once.
  if (offer) history.replaceState(null, "", location.pathname);
  let saved = offer ? null : loadSaved();
  let pairing = offer;
  let local = null;
  let link = null;
  let mounted = null;
  let expected = null;
  let lastFrame = 0;
  let retry = 0;
  let retryTimer = 0;
  let nextId = 0;
  let status = "connecting";
  const calls = new Map();
  const listeners = new Map();
  const statusListeners = new Set();
  const cached = await cachedInterface();
  const tabs = "BroadcastChannel" in window ? new BroadcastChannel(STORE) : null;

  const title = root.querySelector("[data-title]");
  const hint = root.querySelector("[data-hint]");
  const bar = root.querySelector("[data-bar]");
  const button = root.querySelector("[data-action]");
  const splash = (name, { action, run, progress } = {}) => {
    if (mounted) return;
    root.dataset.state = name;
    title.textContent = text[name];
    hint.textContent = text[`${name}Hint`] ?? "";
    button.hidden = !action;
    button.textContent = action ?? "";
    button.onclick = run ?? null;
    bar.hidden = progress === undefined;
    bar.value = progress ?? 0;
  };
  const setStatus = (next) => {
    status = next;
    for (const listener of statusListeners) listener(next);
  };

  const failCalls = () => {
    for (const { reject, timer } of calls.values()) {
      clearTimeout(timer);
      reject(new Error("offline"));
    }
    calls.clear();
  };

  const connection = {
    get status() {
      return status;
    },
    onStatus(listener) {
      statusListeners.add(listener);
      return () => statusListeners.delete(listener);
    },
    on(name, listener) {
      const all = listeners.get(name) ?? new Set();
      listeners.set(name, all.add(listener));
      return () => all.delete(listener);
    },
    call(name, args) {
      if (status !== "connected") return Promise.reject(new Error("offline"));
      const id = (nextId += 1);
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          calls.delete(id);
          reject(new Error("timeout"));
        }, CALL_TIMEOUT);
        calls.set(id, { resolve, reject, timer });
        link.send(callMessage(id, name, args));
      });
    },
    retry() {
      retry = 0;
      dial();
    },
  };

  const mount = async (bytes, hash) => {
    if (mounted === hash) return;
    if (mounted) {
      // The app was updated while this page was open.
      location.reload();
      return;
    }
    try {
      const module = await loadInterface(bytes);
      setStatus("connected");
      module.mount(root, connection);
      mounted = hash;
      root.removeAttribute("data-state");
    } catch (error) {
      console.error(error);
      splash("broken", { action: text.reload, run: () => location.reload() });
    }
  };

  const onMessage = async ({ bytes, binary }) => {
    lastFrame = Date.now();
    if (binary) {
      if (!expected || (await hashOf(bytes)) !== expected.hash) throw new Error("the interface is damaged");
      await keepInterface(bytes);
      await mount(bytes, expected.hash);
      return;
    }
    const message = JSON.parse(decoder.decode(bytes));
    if (message.t === "ui") {
      expected = message;
      if (message.same && !mounted) await mount(cached.bytes, message.hash);
    } else if (message.t === "result") {
      const waiting = calls.get(message.id);
      if (!waiting) return;
      calls.delete(message.id);
      clearTimeout(waiting.timer);
      if (message.error) waiting.reject(new Error(message.error));
      else waiting.resolve(message.value ?? null);
    } else if (message.t === "event") {
      for (const listener of listeners.get(message.name) ?? []) listener(message.value);
    }
  };

  const onReady = (hello) => {
    if (pairing) {
      saved = { ...saved, deviceId: hello.deviceId };
      pairing = null;
      try {
        localStorage.setItem(STORE, JSON.stringify(saved));
      } catch {
        // Without storage the pairing lasts as long as this tab.
      }
    }
    if ((hello.v ?? 0) !== PROTOCOL) {
      const old = (hello.v ?? 0) < PROTOCOL;
      splash(old ? "outdated" : "stale", { action: text.reload, run: () => location.reload() });
      return;
    }
    lastFrame = Date.now();
    retry = 0;
    tabs?.postMessage("here");
    if (mounted) setStatus("connected");
    else splash("loading");
    link.send(interfaceMessage(mounted ?? cached?.hash ?? ""));
  };

  const onClose = ({ reason, ready }) => {
    link = null;
    failCalls();
    if (status === "elsewhere") return;
    if (reason === "closed" && !ready) {
      setStatus("refused");
      splash("refused");
      return;
    }
    setStatus(reason === "offline" ? "offline" : "connecting");
    if (reason === "offline") splash("offline");
    else if (retry > 1) splash("unreachable");
    else splash("connecting");
    // iOS stops timers in the background anyway, and coming back dials at once.
    const wait = Math.min(1_000 * 2 ** retry, reason === "offline" ? 8_000 : 30_000);
    retry += 1;
    clearTimeout(retryTimer);
    retryTimer = setTimeout(dial, wait);
  };

  function dial() {
    clearTimeout(retryTimer);
    if (link) return;
    if (status !== "connecting" && status !== "offline") setStatus("connecting");
    if (retry === 0) splash("connecting");
    link = openLink({
      saved,
      offer: pairing,
      local,
      onReady,
      onMessage,
      onClose,
      onProgress: (size) => {
        lastFrame = Date.now();
        if (!mounted && expected?.size) splash("loading", { progress: size / expected.size });
      },
    });
  }

  if (tabs) {
    tabs.onmessage = () => {
      if (!link || status === "refused") return;
      setStatus("elsewhere");
      link.end("elsewhere");
      splash("elsewhere", { action: text.here, run: connection.retry });
    };
  }
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState !== "visible" || !saved || status === "elsewhere" || status === "refused") return;
    if (!link) {
      retry = 0;
      dial();
      return;
    }
    // A phone that slept can hold a dead socket that still looks open.
    const asked = Date.now();
    const current = link;
    if (status === "connected") current.send(interfaceMessage(mounted ?? ""));
    setTimeout(() => {
      if (link !== current || lastFrame >= asked) return;
      retry = 0;
      current.end("lost");
    }, WAKE_TIMEOUT);
  });
  window.addEventListener("online", () => {
    if (saved && !link && status !== "elsewhere" && status !== "refused") connection.retry();
  });
  window.addEventListener("hashchange", () => location.reload());

  if (pairing) {
    ({ local, saved } = await newDevice(pairing));
  } else if (saved) {
    local = await keyPair(fromBase64(saved.private));
  } else {
    splash("unpaired");
    return;
  }
  dial();
}

const root = globalThis.document?.getElementById("draggy-remote");
if (root) void start(root);
