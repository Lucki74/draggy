import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
// The page a paired phone opens is plain JavaScript the relay serves; these are the same files.
// @ts-expect-error untyped browser module
import { fromBase64, initiate, keyPair, toBase64 } from "../../../../shared/remote-client/noise.js";
// @ts-expect-error untyped browser module
import { deviceMessage, deviceUrl, readOffer } from "../../../../shared/remote-client/client.js";

const fixture = (name: string) =>
  JSON.parse(readFileSync(path.resolve(import.meta.dirname, "../../../../shared/fixtures/remote", name), "utf8")) as {
    cases: { name: string; input: Record<string, string> | string; expected: Record<string, unknown> }[];
  };

const encoder = new TextEncoder();
const decoder = new TextDecoder();

describe("web client handshake", () => {
  for (const testCase of fixture("handshake.json").cases) {
    it(`matches the Rust host: ${testCase.name}`, async () => {
      const input = testCase.input as Record<string, string>;
      const expected = testCase.expected as Record<string, string>;
      const device = await keyPair(fromBase64(input.deviceStatic));
      const ephemeral = await keyPair(fromBase64(input.deviceEphemeral));
      expect(toBase64(device.public)).toBe(expected.devicePublic);

      const dial = await initiate({
        local: device,
        app: fromBase64(expected.appPublic),
        room: fromBase64(input.room),
        secret: input.secret ? fromBase64(input.secret) : null,
        payload: encoder.encode(input.hello),
        ephemeral,
      });
      expect(toBase64(dial.frame)).toBe(expected.first);

      const { transport, payload } = await dial.finish(fromBase64(expected.answer));
      expect(decoder.decode(payload)).toBe(input.answer);
      expect(toBase64(await transport.seal(encoder.encode(input.message)))).toBe(expected.sealed);
      expect(decoder.decode(await transport.open(fromBase64(expected.reply)))).toBe(input.message);
    });
  }

  it("refuses an answer that was tampered with", async () => {
    const testCase = fixture("handshake.json").cases[0];
    const input = testCase.input as Record<string, string>;
    const expected = testCase.expected as Record<string, string>;
    const dial = await initiate({
      local: await keyPair(fromBase64(input.deviceStatic)),
      app: fromBase64(expected.appPublic),
      room: fromBase64(input.room),
      secret: fromBase64(input.secret),
      payload: encoder.encode(input.hello),
      ephemeral: await keyPair(fromBase64(input.deviceEphemeral)),
    });
    const answer = fromBase64(expected.answer);
    answer[answer.length - 1] ^= 1;
    await expect(dial.finish(answer)).rejects.toThrow();
  });
});

describe("web client messages", () => {
  const build: Record<string, () => string> = {
    prompt: () => deviceMessage("prompt", { text: "fix the failing test" }),
    "new chat with a request": () => deviceMessage("new", { text: "summarise the diff" }),
    "new chat alone": () => deviceMessage("new"),
    stop: () => deviceMessage("stop"),
    allow: () => deviceMessage("answer", { id: "a1", allow: true }),
    deny: () => deviceMessage("answer", { id: "a1", allow: false }),
    "code prompt": () => deviceMessage("prompt", { text: "fix the failing test", code: true }),
    "chat prompt": () => deviceMessage("prompt", { text: "fix the failing test", code: false }),
    "code new chat": () => deviceMessage("new", { code: true }),
    rpc: () => deviceMessage("rpc", { id: "r1", channel: "fs:read", args: ["p", "a.txt"] }),
    listen: () => deviceMessage("listen", { channel: "shell:data" }),
    unlisten: () => deviceMessage("unlisten", { channel: "shell:data" }),
  };
  it("builds every message the app accepts, exactly as the fixture has it", () => {
    const ok = fixture("messages.json").cases.filter((one) => one.expected.ok);
    expect(ok.map((one) => one.name).sort()).toEqual(Object.keys(build).sort());
    for (const testCase of ok) expect(build[testCase.name](), testCase.name).toBe(testCase.input);
  });

  it("reads only a well-formed offer", () => {
    const offer = { v: 1, relay: "wss://relay.example.org", room: "r", key: "k", secret: "s" };
    expect(readOffer(`#${toBase64(encoder.encode(JSON.stringify(offer)))}`)).toEqual(offer);
    expect(readOffer("#")).toBeNull();
    expect(readOffer("#not-base64-json")).toBeNull();
    const http = { ...offer, relay: "https://relay.example.org" };
    expect(readOffer(`#${toBase64(encoder.encode(JSON.stringify(http)))}`)).toBeNull();
    expect(deviceUrl("wss://relay.example.org/", "abc")).toBe("wss://relay.example.org/device/abc");
  });
});
