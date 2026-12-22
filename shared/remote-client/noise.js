// The device's side of Draggy's two Noise handshakes, on WebCrypto alone: X25519, AES-GCM, SHA-256 and HMAC.
// Pairing runs Noise_IKpsk1_25519_AESGCM_SHA256 and later sessions Noise_IK_25519_AESGCM_SHA256. The Rust side is
// core/crates/remote/src/noise.rs, and shared/fixtures/remote/handshake.json holds the bytes both must produce.

export const PAIR = "Noise_IKpsk1_25519_AESGCM_SHA256";
export const CONNECT = "Noise_IK_25519_AESGCM_SHA256";
export const PAIR_TAG = 1;
export const CONNECT_TAG = 2;

const subtle = globalThis.crypto.subtle;
const encoder = new TextEncoder();
const PKCS8 = Uint8Array.from([0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x6e, 0x04, 0x22, 0x04, 0x20]);
const BASE = new Uint8Array(32);
BASE[0] = 9;

export function concat(...parts) {
  const out = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}

export function toBase64(bytes) {
  let text = "";
  for (const byte of bytes) text += String.fromCharCode(byte);
  return btoa(text).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function fromBase64(text) {
  const plain = atob(text.replace(/-/g, "+").replace(/_/g, "/"));
  return Uint8Array.from(plain, (char) => char.charCodeAt(0));
}

async function sha256(bytes) {
  return new Uint8Array(await subtle.digest("SHA-256", bytes));
}

async function hmac(key, data) {
  const imported = await subtle.importKey("raw", key, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  return new Uint8Array(await subtle.sign("HMAC", imported, data));
}

async function hkdf(chainingKey, input, outputs) {
  const temp = await hmac(chainingKey, input);
  const out = [];
  let previous = new Uint8Array(0);
  for (let index = 1; index <= outputs; index++) {
    previous = await hmac(temp, concat(previous, Uint8Array.of(index)));
    out.push(previous);
  }
  return out;
}

function nonce(counter) {
  const bytes = new Uint8Array(12);
  new DataView(bytes.buffer).setBigUint64(4, BigInt(counter), false);
  return bytes;
}

async function aesKey(raw) {
  return subtle.importKey("raw", raw, { name: "AES-GCM" }, false, ["encrypt", "decrypt"]);
}

async function encrypt(key, counter, ad, plain) {
  const sealed = await subtle.encrypt({ name: "AES-GCM", iv: nonce(counter), additionalData: ad }, key, plain);
  return new Uint8Array(sealed);
}

async function decrypt(key, counter, ad, sealed) {
  const plain = await subtle.decrypt({ name: "AES-GCM", iv: nonce(counter), additionalData: ad }, key, sealed);
  return new Uint8Array(plain);
}

/** An X25519 private key from its 32 raw bytes. */
export async function importPrivate(raw) {
  return subtle.importKey("pkcs8", concat(PKCS8, raw), { name: "X25519" }, true, ["deriveBits"]);
}

async function importPublic(raw) {
  return subtle.importKey("raw", raw, { name: "X25519" }, true, []);
}

async function dh(privateKey, publicRaw) {
  const bits = await subtle.deriveBits({ name: "X25519", public: await importPublic(publicRaw) }, privateKey, 256);
  return new Uint8Array(bits);
}

/** The key pair for 32 raw private bytes: { private: CryptoKey, raw, public }. */
export async function keyPair(raw) {
  const privateKey = await importPrivate(raw);
  return { private: privateKey, raw, public: await dh(privateKey, BASE) };
}

/** A new key pair. */
export async function newKeyPair() {
  const raw = globalThis.crypto.getRandomValues(new Uint8Array(32));
  return keyPair(raw);
}

class Symmetric {
  constructor(name) {
    const bytes = encoder.encode(name);
    this.h = bytes.length <= 32 ? concat(bytes, new Uint8Array(32 - bytes.length)) : null;
    this.name = bytes;
    this.k = null;
    this.n = 0;
  }

  async init() {
    if (!this.h) this.h = await sha256(this.name);
    this.ck = this.h;
  }

  async mixHash(data) {
    this.h = await sha256(concat(this.h, data));
  }

  async mixKey(input) {
    const [ck, key] = await hkdf(this.ck, input, 2);
    this.ck = ck;
    this.k = await aesKey(key);
    this.n = 0;
  }

  async mixKeyAndHash(input) {
    const [ck, hash, key] = await hkdf(this.ck, input, 3);
    this.ck = ck;
    await this.mixHash(hash);
    this.k = await aesKey(key);
    this.n = 0;
  }

  async encryptAndHash(plain) {
    const out = this.k ? await encrypt(this.k, this.n++, this.h, plain) : plain;
    await this.mixHash(out);
    return out;
  }

  async decryptAndHash(sealed) {
    const out = this.k ? await decrypt(this.k, this.n++, this.h, sealed) : sealed;
    await this.mixHash(sealed);
    return out;
  }

  async split() {
    const [send, receive] = await hkdf(this.ck, new Uint8Array(0), 2);
    return { send: await aesKey(send), receive: await aesKey(receive) };
  }
}

/** Encrypted messages after the handshake, each way with its own counter. */
export class Transport {
  constructor(keys) {
    this.keys = keys;
    this.sent = 0;
    this.received = 0;
  }

  async seal(plain) {
    return encrypt(this.keys.send, this.sent++, new Uint8Array(0), plain);
  }

  async open(sealed) {
    return decrypt(this.keys.receive, this.received++, new Uint8Array(0), sealed);
  }
}

/**
 * Writes the first handshake message. `local` is the device's key pair, `app` the app's public key, `room` the
 * room's bytes, `secret` the pairing secret or null, `ephemeral` a fixed key pair for the fixture or null.
 * Returns { frame, finish(answer) -> { transport, payload } }; `frame` starts with the handshake's tag.
 */
export async function initiate({ local, app, room, secret, payload, ephemeral }) {
  const state = new Symmetric(secret ? PAIR : CONNECT);
  await state.init();
  await state.mixHash(concat(encoder.encode("draggy-remote-1"), room));
  await state.mixHash(app);
  const e = ephemeral ?? (await newKeyPair());
  await state.mixHash(e.public);
  if (secret) await state.mixKey(e.public);
  await state.mixKey(await dh(e.private, app));
  const sealedStatic = await state.encryptAndHash(local.public);
  await state.mixKey(await dh(local.private, app));
  if (secret) await state.mixKeyAndHash(secret);
  const sealedPayload = await state.encryptAndHash(payload);
  const frame = concat(Uint8Array.of(secret ? PAIR_TAG : CONNECT_TAG), e.public, sealedStatic, sealedPayload);
  return {
    frame,
    async finish(answer) {
      if (answer.length < 48) throw new Error("short answer");
      const re = answer.slice(0, 32);
      await state.mixHash(re);
      if (secret) await state.mixKey(re);
      await state.mixKey(await dh(e.private, re));
      await state.mixKey(await dh(local.private, re));
      const payload = await state.decryptAndHash(answer.slice(32));
      return { transport: new Transport(await state.split()), payload };
    },
  };
}
