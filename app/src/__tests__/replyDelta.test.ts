import fs from "node:fs";
import path from "node:path";
import { describe, expect, it, vi } from "vitest";
import type { CoreAgentEvent, CoreEventBody } from "../agent/coreBridge";
import { createReplyReader } from "../agent/replyDelta";
import type { SearchStep } from "../types";

interface Snapshot {
  content?: string;
  textContent?: string;
  steps: SearchStep[];
}

/** `each_snapshot_is_sent_as_the_shared_fixture_says` in `src-tauri/src/agent/chats/delta.rs` writes what this reads. */
const FIXTURE = path.resolve(import.meta.dirname, "../../../shared/fixtures/agentevents/reply-deltas.json");
const { cases } = JSON.parse(fs.readFileSync(FIXTURE, "utf8")) as {
  cases: { name: string; events: { snapshot: Snapshot; sent: CoreEventBody }[] }[];
};

const event = (body: CoreEventBody, runId = "run"): CoreAgentEvent => ({ runId, chatId: "chat", revision: 1, ...body });
const patch = (content: string, steps: SearchStep[] = []) => event({ type: "patch", content, textContent: content, steps });
const more = (seq: number, keep: number, add: string) =>
  event({ type: "delta", seq, text: { content: { keep, add }, textContent: { keep, add } }, stepCount: 0, steps: [] });

describe("the reply of a running turn", () => {
  it.each(cases)("$name", ({ events }) => {
    const resend = vi.fn();
    const reader = createReplyReader(resend);
    for (const { snapshot, sent } of events) {
      const type = snapshot.content === undefined ? "steps" : "patch";
      expect(reader.read(event(sent))).toEqual({ ...event({ type, ...snapshot } as CoreEventBody) });
    }
    expect(resend).not.toHaveBeenCalled();
  });

  it("drops what it cannot place, and asks again only once a request settled", async () => {
    let settleRequest = () => {};
    const resend = vi.fn(() => new Promise<void>((settle) => { settleRequest = settle; }));
    const reader = createReplyReader(resend);
    reader.read(patch("One"));
    expect(reader.read(more(2, 3, " three"))).toBeNull();
    expect(reader.read(more(3, 9, " four"))).toBeNull();
    expect(resend.mock.calls).toEqual([["run"]]);

    settleRequest();
    await new Promise((settled) => setTimeout(settled));
    expect(reader.read(more(4, 14, " five"))).toBeNull();
    expect(resend).toHaveBeenCalledTimes(2);

    reader.read(patch("One two"));
    expect(reader.read(more(1, 7, " three"))).toMatchObject({ content: "One two three" });
  });

  it("asks for a whole snapshot of a run it never heard, as after a reload", () => {
    const resend = vi.fn(async () => {});
    expect(createReplyReader(resend).read(more(7, 3, " two"))).toBeNull();
    expect(resend).toHaveBeenCalledWith("run");
  });

  it("keeps the steps that did not change as the same objects", () => {
    const reader = createReplyReader(vi.fn());
    const steps: SearchStep[] = [{ id: "a", type: "thinking", content: "a" }, { id: "b", type: "thinking", content: "b" }];
    reader.read(patch("", steps));
    const next = reader.read(event({ type: "delta", seq: 1, stepCount: 2, steps: [{ index: 1, set: { content: "c" } }] }));
    if (next?.type !== "steps") throw new Error("no steps");
    expect(next.steps[0]).toBe(steps[0]);
    expect(next.steps[1]).toEqual({ id: "b", type: "thinking", content: "c" });
  });
});
