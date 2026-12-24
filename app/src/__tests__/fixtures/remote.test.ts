import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
// The page a paired phone opens is plain JavaScript the relay serves; these are the same files.
// @ts-expect-error untyped browser module
import { fromBase64, initiate, keyPair, toBase64 } from "../../../../shared/remote-client/noise.js";
// @ts-expect-error untyped browser module
import { callMessage, deviceUrl, interfaceMessage, joiner, newDevice, piecesOf, readOffer } from "../../../../shared/remote-client/client.js";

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

  it("keeps the key it paired with, so a reload connects as the same device", async () => {
    const { local, saved } = await newDevice({ relay: "wss://relay.example", room: "room", key: "key", secret: "once" });
    const again = await keyPair(fromBase64(saved.private));
    expect(toBase64(again.public)).toBe(toBase64(local.public));
    expect(saved).not.toHaveProperty("secret");
  });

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
    interface: () => interfaceMessage(""),
    "interface it already has": () => interfaceMessage("a1b2c3"),
    call: () => callMessage(1, "chats.open", { chatId: "a" }),
    "call without arguments": () => callMessage(2, "chats.list"),
  };
  it("builds every message the app accepts, exactly as the fixture has it", () => {
    const ok = fixture("messages.json").cases.filter((one) => one.expected.ok);
    expect(ok.map((one) => one.name).sort()).toEqual(Object.keys(build).sort());
    for (const testCase of ok) expect(build[testCase.name](), testCase.name).toBe(testCase.input);
  });

  it("cuts and joins pieces as the Rust host does", () => {
    for (const testCase of fixture("pieces.json").cases) {
      const input = testCase.input as unknown as { binary: boolean; bytes: number };
      const bytes = Uint8Array.from({ length: input.bytes }, (_, index) => index % 251);
      const pieces: Uint8Array[] = piecesOf(bytes, input.binary);
      expect(pieces.map((piece) => ({ flags: piece[0], bytes: piece.length - 1 })), testCase.name).toEqual(testCase.expected);
      const incoming = joiner();
      const whole = pieces.map((piece) => incoming.push(piece));
      expect(whole.slice(0, -1).every((one) => one === null)).toBe(true);
      const last = whole.at(-1);
      expect(last.binary).toBe(input.binary);
      expect(Buffer.compare(last.bytes, bytes)).toBe(0);
    }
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
