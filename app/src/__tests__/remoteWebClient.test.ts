import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
// @ts-expect-error untyped browser module
import { deviceMessage } from "../../../shared/remote-client/client.js";
import { remoteMessages, remoteText } from "../remote/messages";

const messages = JSON.parse(readFileSync(path.resolve(import.meta.dirname, "../../../shared/fixtures/remote/messages.json"), "utf8")) as {
  cases: { name: string; input: string; expected: { ok: boolean } }[];
};

describe("remote web protocol", () => {
  it("builds every valid fixture message", () => {
    const builders: Record<string, () => string> = {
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
    const valid = messages.cases.filter((one) => one.expected.ok);
    expect(valid.map((one) => one.name).sort()).toEqual(Object.keys(builders).sort());
    for (const testCase of valid) expect(builders[testCase.name]()).toBe(testCase.input);
  });

  it("builds RPC and subscription messages", () => {
    expect(JSON.parse(deviceMessage("rpc", { id: "r1", channel: "fs:read", args: ["p", "a.txt"] }))).toEqual({
      t: "rpc", id: "r1", channel: "fs:read", args: ["p", "a.txt"],
    });
    expect(JSON.parse(deviceMessage("listen", { channel: "shell:data" }))).toEqual({ t: "listen", channel: "shell:data" });
    expect(JSON.parse(deviceMessage("unlisten", { channel: "shell:data" }))).toEqual({ t: "unlisten", channel: "shell:data" });
  });
});

describe("phone translations", () => {
  it("ships the same keys in all four languages", () => {
    const english = Object.keys(remoteMessages.en).sort();
    for (const language of ["fr", "es", "ru"] as const) {
      expect(Object.keys(remoteMessages[language]).sort()).toEqual(english);
    }
  });

  it("uses English for an unknown key", () => {
    expect(remoteText("fr", "refresh")).toBe("Actualiser");
    expect(remoteText("en", "not-a-key")).toBe("not-a-key");
  });
});
