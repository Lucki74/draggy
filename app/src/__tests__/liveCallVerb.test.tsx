// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { runAgentTurn, type AgentHost } from "../agent/agentLoop";
import { defaultSettings } from "../app/settings";
import LiveArgs from "../chat/LiveArgs";
import { translate } from "../i18n";
import { registerTool, resetRegistry } from "../tools/registry";
import type { SearchStep } from "../types";

const MODEL = "test-model";

afterEach(() => {
  cleanup();
  resetRegistry();
  vi.unstubAllGlobals();
});

/** One turn in `language` whose model writes a call's arguments piece by piece. Returns the live row after each piece. */
async function liveRows(language: string, tool: string, pieces: string[]): Promise<string[]> {
  const t = (key: string) => translate(language, key);
  const controller = new AbortController();
  const encoder = new TextEncoder();
  let shown: SearchStep[] = [];
  const rows: string[] = [];
  /** The line on screen now, as the chat draws it. */
  const look = () => {
    const step = shown.find((entry) => entry.type === "tool_call");
    if (!step) return;
    render(<LiveArgs step={step} t={t} />);
    rows.push([...screen.getByTestId("live-args").querySelectorAll(".rail-row button > span")].map((part) => part.textContent).join(" | "));
    cleanup();
  };

  registerTool({ name: tool, group: "files", description: "", parameters: {}, required: [], usage: "", annotations: { readOnly: true }, run: async () => "" });
  vi.stubGlobal("draggy", {
    gguf: {
      status: async () => ({ running: true, model: MODEL, contextSize: 4096 }),
      listModels: async () => [{ filename: MODEL, contextLength: 32768, capabilities: ["tools"] }],
      start: async () => ({ success: true }),
    },
  });
  vi.stubGlobal("fetch", async (url: string) => {
    if (url !== "draggy-ai://chat") return new Response("", { status: 404 });
    let sent = 0;
    const body = new ReadableStream<Uint8Array>(
      {
        async pull(stream) {
          // Slower than the loop's update interval, so each piece reaches the screen before the next one.
          await new Promise((done) => setTimeout(done, 80));
          if (sent > 0) look();
          if (sent === pieces.length) {
            controller.abort();
            stream.error(new DOMException("stopped", "AbortError"));
            return;
          }
          const call = { index: 0, ...(sent === 0 ? { id: "call_1" } : {}), function: { ...(sent === 0 ? { name: tool } : {}), arguments: pieces[sent] } };
          sent += 1;
          stream.enqueue(encoder.encode(`data: ${JSON.stringify({ choices: [{ delta: { tool_calls: [call] }, finish_reason: null }] })}\n\n`));
        },
      },
      { highWaterMark: 0 },
    );
    return new Response(body, { status: 200 });
  });

  const host = { t, onPatch: (patch) => (shown = patch.steps), onSteps: (steps) => (shown = steps), onOutOfContext: () => {}, onMetrics: () => {} } as AgentHost;
  await runAgentTurn(
    {
      model: MODEL,
      settings: { ...defaultSettings, modelName: MODEL, fixedContextSize: 4096, memoryEnabled: false },
      environment: { webMode: "on", codeExecution: false, libraryReady: false, hasSkills: false } as never,
      messages: [{ id: "u1", role: "user", content: "Vas-y." } as never],
      signal: controller.signal,
    },
    host,
  );
  return rows;
}

describe("a call that is still being written, in French", () => {
  it.each([
    ["search_web", ['{"query": "prix', " du beurre"], "Recherche de"],
    ["read_file", ['{"path": "src/', "main.ts"], "Lecture de"],
    ["write_file", ['{"path": "notes.txt"', ', "content": "Bonj'], "Écriture de"],
    // A tool without words of its own is named, as an MCP tool's step does.
    ["git_commit", ['{"message": "Corrige', " le menu"], "Appel de"],
  ])("%s", async (tool, pieces, verb) => {
    const rows = await liveRows("fr", tool, pieces);
    expect(rows.length).toBe(pieces.length);
    for (const row of rows) expect(row.split(" | ")[0]).toBe(verb);
  });
});
