// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
vi.mock("../../../shared/remote-client/noise.js", () => {
  let failSeal = false;
  const transport = {
    seal: async (bytes: Uint8Array) => {
      if (failSeal) throw new Error("seal failed");
      return bytes;
    },
    open: async (bytes: Uint8Array) => bytes,
  };
  return {
    CONNECT_TAG: 2,
    PAIR_TAG: 1,
    fromBase64: () => new Uint8Array(32),
    toBase64: () => "saved",
    keyPair: async () => ({ raw: new Uint8Array(32) }),
    newKeyPair: async () => ({ raw: new Uint8Array(32) }),
    initiate: async () => ({
      frame: new Uint8Array([2]),
      finish: async () => ({
        transport,
        payload: new TextEncoder().encode('{"deviceId":"phone"}'),
      }),
    }),
    __failSeal: (value: boolean) => { failSeal = value; },
  };
});

import { createRemoteClient } from "../remote/client";
// @ts-expect-error test-only hook from the mocked noise module
import { __failSeal } from "../../../shared/remote-client/noise.js";

const saved = {
  relay: "wss://relay.example.org",
  room: "AAAAAAAAAAAAAAAAAAAAAA",
  key: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
  private: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
};

class FakeSocket {
  static OPEN = 1;
  static instances: FakeSocket[] = [];
  readyState = FakeSocket.OPEN;
  binaryType = "arraybuffer";
  sent: ArrayBuffer[] = [];
  listeners = new Map<string, (event: unknown) => void>();
  url: string;
  constructor(url: string) {
    this.url = url;
    FakeSocket.instances.push(this);
  }
  addEventListener(name: string, callback: (event: unknown) => void) {
    this.listeners.set(name, callback);
  }
  send(data: ArrayBuffer) {
    this.sent.push(data);
  }
  close() {
    this.readyState = 3;
    this.listeners.get("close")?.({ reason: "closed" });
  }
  open() {
    this.readyState = FakeSocket.OPEN;
    this.listeners.get("open")?.({});
  }
  message(data: ArrayBuffer) {
    this.listeners.get("message")?.({ data });
  }
}

async function connect(events: Parameters<typeof createRemoteClient>[0] = {}) {
  const client = createRemoteClient(events);
  await vi.advanceTimersByTimeAsync(0);
  const socket = FakeSocket.instances[0];
  socket.open();
  socket.message(new ArrayBuffer(1));
  await vi.advanceTimersByTimeAsync(0);
  return { client, socket };
}

describe("remote browser client lifecycle", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    FakeSocket.instances = [];
    vi.stubGlobal("WebSocket", FakeSocket);
    vi.stubGlobal("location", { hash: "", pathname: "/", replaceState: vi.fn() });
    vi.stubGlobal("history", { replaceState: vi.fn() });
    vi.stubGlobal("localStorage", {
      getItem: vi.fn(() => JSON.stringify({ ...saved, key: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA" })), 
      setItem: vi.fn(),
      removeItem: vi.fn(),
    });
    vi.stubGlobal("navigator", { userAgent: "test" });
    vi.stubGlobal("addEventListener", vi.fn());
    vi.stubGlobal("removeEventListener", vi.fn());
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("schedules a retry after a socket close", async () => {
    const client = createRemoteClient();
    await vi.advanceTimersByTimeAsync(0);
    expect(FakeSocket.instances).toHaveLength(1);
    FakeSocket.instances[0].close();
    await vi.advanceTimersByTimeAsync(1000);
    expect(FakeSocket.instances).toHaveLength(2);
    client.dispose();
  });

  it("rejects an RPC when sealing fails and allows a later send", async () => {
    const { client, socket } = await connect();
    __failSeal(true);
    const first = client.rpc("fs:list", ["workspace"]);
    const failure = expect(first).rejects.toMatchObject({ code: "requestFailed" });
    await vi.advanceTimersByTimeAsync(0);
    await failure;
    __failSeal(false);
    const result = client.rpc("gguf:status");
    await vi.advanceTimersByTimeAsync(0);
    expect(socket.sent.length).toBeGreaterThan(1);
    client.dispose();
    await expect(result).rejects.toMatchObject({ code: "forgot" });
  });

  it("starts a new assistant bubble for each reset snapshot", async () => {
    const replies: string[] = [];
    const { client, socket } = await connect({ onReplySnapshot: (text) => replies.push(text) });
    socket.message(new TextEncoder().encode(JSON.stringify({ t: "replySnapshot", text: "first", reset: true })).buffer as ArrayBuffer);
    await vi.advanceTimersByTimeAsync(0);
    socket.message(new TextEncoder().encode(JSON.stringify({ t: "replySnapshot", text: "second", reset: true })).buffer as ArrayBuffer);
    await vi.advanceTimersByTimeAsync(0);
    expect(replies).toEqual(["first", "second"]);
    client.dispose();
  });

  it("joins pieces of one reply snapshot", async () => {
    const replies: string[] = [];
    const { client, socket } = await connect({ onReplySnapshot: (text) => replies.push(text) });
    socket.message(new TextEncoder().encode(JSON.stringify({ t: "replySnapshot", text: "hel", reset: true, more: true })).buffer as ArrayBuffer);
    socket.message(new TextEncoder().encode(JSON.stringify({ t: "replySnapshot", text: "lo" })).buffer as ArrayBuffer);
    await vi.advanceTimersByTimeAsync(0);
    expect(replies).toEqual(["hello"]);
    client.dispose();
  });
});
