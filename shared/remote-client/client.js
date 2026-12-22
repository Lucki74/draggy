// The page a paired device opens. The QR code's link carries the pairing offer after the #, which never reaches the
// relay. After pairing, the device keeps its key and the app's in localStorage and dials the app on every visit.

import { CONNECT_TAG, PAIR_TAG, fromBase64, initiate, keyPair, newKeyPair, toBase64 } from "./noise.js";

const STORE = "draggy-remote";
const encoder = new TextEncoder();
const decoder = new TextDecoder();

/** The JSON for one message to the app. Each shape is in shared/fixtures/remote/messages.json. */
export function deviceMessage(kind, fields = {}) {
  switch (kind) {
    case "prompt": {
      const explicit = Object.prototype.hasOwnProperty.call(fields, "code");
      return JSON.stringify(explicit
        ? { t: "prompt", text: fields.text, code: Boolean(fields.code) }
        : { t: "prompt", text: fields.text });
    }
    case "new": {
      const explicit = Object.prototype.hasOwnProperty.call(fields, "code");
      const base = fields.text ? { t: "new", text: fields.text } : { t: "new" };
      return JSON.stringify(explicit ? { ...base, code: Boolean(fields.code) } : base);
    }
    case "stop":
      return JSON.stringify({ t: "stop" });
    case "answer":
      return JSON.stringify({ t: "answer", id: fields.id, allow: Boolean(fields.allow) });
    case "rpc":
      return JSON.stringify({ t: "rpc", id: fields.id, channel: fields.channel, args: fields.args ?? [] });
    case "listen":
      return JSON.stringify({ t: "listen", channel: fields.channel });
    case "unlisten":
      return JSON.stringify({ t: "unlisten", channel: fields.channel });
    default:
      throw new Error(`unknown message ${kind}`);
  }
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
  if (/iPad/.test(agent)) return "iPad";
  if (/Android/.test(agent)) return "Android device";
  if (/Mac/.test(agent)) return "Mac";
  if (/Windows/.test(agent)) return "Windows PC";
  if (/Linux/.test(agent)) return "Linux PC";
  return "Device";
}

function element(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function start(root) {
  const log = root.querySelector("#log");
  const state = root.querySelector("#state");
  const form = root.querySelector("#form");
  const input = root.querySelector("#input");
  const stop = root.querySelector("#stop");
  const fresh = root.querySelector("#new");
  const forget = root.querySelector("#forget");
  let socket = null;
  let transport = null;
  let queue = Promise.resolve();
  let partial = null;
  let retry = 1000;
  let closedForGood = false;

  const show = (text) => {
    state.textContent = text;
  };
  const add = (className, text) => {
    const node = element("div", `entry ${className}`, text);
    log.append(node);
    node.scrollIntoView({ block: "end" });
    return node;
  };

  const send = (json) => {
    if (!transport || socket?.readyState !== WebSocket.OPEN) {
      add("notice", "Not connected yet.");
      return;
    }
    queue = queue.then(async () => socket.send(await transport.seal(encoder.encode(json))));
  };

  const approval = (message) => {
    const card = add("approval", message.text);
    const row = element("div", "actions");
    const answer = (allow) => {
      send(deviceMessage("answer", { id: message.id, allow }));
      row.replaceWith(element("div", "answered", allow ? "Allowed" : "Denied"));
    };
    const allow = element("button", "allow", "Allow");
    allow.addEventListener("click", () => answer(true));
    const deny = element("button", "deny", "Deny");
    deny.addEventListener("click", () => answer(false));
    row.append(allow, deny);
    card.append(row);
  };

  const receive = (message) => {
    switch (message.t) {
      case "reply":
        partial = (partial ?? "") + message.text;
        if (!message.more) {
          add("reply", partial);
          partial = null;
        }
        break;
      case "status":
        show(message.working ? "Working..." : "Connected");
        stop.hidden = !message.working;
        break;
      case "approval":
        approval(message);
        break;
      case "notice":
        add("notice", message.text);
        break;
    }
  };

  const dial = async () => {
    const offer = readOffer(location.hash);
    let saved = loadSaved();
    let pairing = null;
    let local;
    if (offer) {
      local = await newKeyPair();
      pairing = offer;
      saved = { relay: offer.relay, room: offer.room, key: offer.key, private: toBase64(local.raw) };
      history.replaceState(null, "", location.pathname);
    } else if (saved) {
      local = await keyPair(fromBase64(saved.private));
    } else {
      show("Scan the QR code in Draggy, under Settings, Remote access.");
      return;
    }
    show(pairing ? "Pairing..." : "Connecting...");
    const hello = pairing ? JSON.stringify({ name: deviceName() }) : "{}";
    const handshake = await initiate({
      local,
      app: fromBase64(saved.key),
      room: fromBase64(saved.room),
      secret: pairing ? fromBase64(pairing.secret) : null,
      payload: encoder.encode(hello),
    });
    const tag = handshake.frame[0];
    if (tag !== (pairing ? PAIR_TAG : CONNECT_TAG)) throw new Error("bad handshake");
    socket = new WebSocket(deviceUrl(saved.relay, saved.room));
    socket.binaryType = "arraybuffer";
    let answered = false;
    socket.addEventListener("open", () => socket.send(handshake.frame));
    socket.addEventListener("message", (event) => {
      const bytes = new Uint8Array(event.data);
      queue = queue.then(async () => {
        if (!answered) {
          answered = true;
          const done = await handshake.finish(bytes);
          transport = done.transport;
          if (pairing) {
            const { deviceId } = JSON.parse(decoder.decode(done.payload));
            localStorage.setItem(STORE, JSON.stringify({ ...saved, deviceId }));
            add("notice", "Paired. This page now reaches Draggy whenever the app is open.");
          }
          retry = 1000;
          show("Connected");
          return;
        }
        receive(JSON.parse(decoder.decode(await transport.open(bytes))));
      }).catch(() => socket.close());
    });
    socket.addEventListener("close", (event) => {
      transport = null;
      stop.hidden = true;
      if (pairing && !answered) {
        show("Pairing failed. Open a new QR code in Draggy and scan it again.");
        return;
      }
      if (closedForGood) return;
      show(event.reason === "offline" ? "Draggy is not running. Retrying..." : "Disconnected. Retrying...");
      setTimeout(() => dial().catch(() => show("Could not connect.")), retry);
      retry = Math.min(retry * 2, 30000);
    });
  };

  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const text = input.value.trim();
    if (!text) return;
    add("prompt", text);
    send(deviceMessage("prompt", { text }));
    input.value = "";
  });
  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      form.requestSubmit();
    }
  });
  stop.addEventListener("click", () => send(deviceMessage("stop")));
  fresh.addEventListener("click", () => {
    log.replaceChildren();
    send(deviceMessage("new"));
  });
  forget.addEventListener("click", () => {
    closedForGood = true;
    localStorage.removeItem(STORE);
    socket?.close();
    log.replaceChildren();
    show("This device forgot its pairing. Revoke it in Draggy too.");
  });
  // A new link opened in this tab only changes what follows the #, which reloads nothing by itself.
  addEventListener("hashchange", () => {
    if (readOffer(location.hash)) location.reload();
  });
  dial().catch(() => show("Could not connect. This browser may lack X25519 in WebCrypto."));
}

if (typeof document !== "undefined" && document.getElementById("draggy-remote")) {
  start(document.getElementById("draggy-remote"));
}
