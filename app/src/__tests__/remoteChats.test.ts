import { describe, expect, it } from "vitest";
import { answerFor, approvalText, deviceOf, keepPaired, qrSource, readChatMap, resolveChat } from "../remote/chats";

describe("remote chats", () => {
  it("allows once or refuses, never remembers", () => {
    expect(answerFor(true)).toBe("once");
    expect(answerFor(false)).toBe("no");
  });

  it("words the question", () => {
    expect(approvalText({ id: "1", tool: "bash", target: "ls", reason: "runs a command" }, { ask: "Allow" })).toContain("Allow bash");
  });

  it("keeps one chat per device, and drops a revoked device's", () => {
    const first = resolveChat({}, "d1", "c1");
    expect(first).toMatchObject({ chatId: "c1", created: true });
    expect(resolveChat(first.map, "d1", "c2")).toMatchObject({ chatId: "c1", created: false });
    expect(resolveChat(first.map, "d1", "c3", true)).toMatchObject({ chatId: "c3", created: true });
    expect(deviceOf(first.map, "c1")).toBe("d1");
    expect(keepPaired({ d1: "c1", d2: "c2" }, ["d2"])).toEqual({ d2: "c2" });
  });

  it("reads a damaged save as empty", () => {
    expect(readChatMap("nope")).toEqual({});
    expect(readChatMap('{"1":"a","2":5}')).toEqual({ "1": "a" });
  });

  it("shows the QR code as an image, never as markup", () => {
    expect(qrSource('<svg onload="x()"></svg>')).toMatch(/^data:image\/svg\+xml;charset=utf-8,%3Csvg/);
  });
});
