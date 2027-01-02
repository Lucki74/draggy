// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { AssistantTurn, type AssistantTurnProps } from "../chat/AssistantTurn";
import { defaultSettings } from "../app/settings";
import { shownMessage, switchAt } from "../agent/turnHistory";
import { rewindCut } from "../chat/rewind";
import { translations } from "../translations";
import { translate } from "../i18n";
import budgetGuard from "../../../shared/fixtures/agentstate/budgetGuard.json";
import type { Message, SearchStep } from "../types";

afterEach(cleanup);

const t = (key: string) => translations.en[key] || key;

const baseMessage = (extra: Partial<Message> = {}): Message => ({
  id: "m1",
  role: "assistant",
  content: "Partial answer",
  ...extra,
});

function renderTurn(
  message: Message,
  overrides: Partial<AssistantTurnProps> = {},
  steps: SearchStep[] = [],
) {
  const props: AssistantTurnProps = {
    msg: message,
    displayMsg: message,
    idx: 0,
    text: message.content,
    steps,
    live: false,
    isGenerating: false,
    isLast: true,
    onRegenerate: vi.fn(),
    onResume: vi.fn(),
    onSwitchVersion: vi.fn(),
    copiedIndex: null,
    copyToClipboard: vi.fn(),
    settings: defaultSettings,
    totalVersions: 1,
    currentVersionIndex: 0,
    t,
    ...overrides,
  };
  render(<AssistantTurn {...props} />);
  return props;
}

/** The failed reply's two lines both runtimes write for a budget stop, in each language. */
const budgetFailures = (budgetGuard.cases as { input: Record<string, unknown>; expected: { headline: string; sentence: string } }[]).filter(
  (fixture) => fixture.input.op === "budgetFailure",
);

describe("a reply the budget stopped", () => {
  it.each(budgetFailures.map((fixture) => [fixture.input.language as string, fixture.expected] as const))(
    "shows its two lines in %s as written, amounts and all",
    (language, lines) => {
      renderTurn(baseMessage({ failed: true, errorKind: "budget", error: lines.sentence, content: "" }), {
        t: (key) => translate(language, key),
      });
      expect(screen.getByText(lines.headline)).toBeTruthy();
      const detail = screen.getByText(lines.headline).nextElementSibling;
      expect(detail?.textContent).toBe(lines.sentence);
      expect(screen.getByRole("button", { name: translate(language, "budgetContinue") })).toBeTruthy();
    },
  );
});

describe("failed replies", () => {
  it("shows a friendly line per error kind with the raw error muted", () => {
    renderTurn(baseMessage({ failed: true, errorKind: "network", error: "ECONNRESET 42" }));

    expect(screen.getByText(t("errorKindNetwork"))).toBeTruthy();
    expect(screen.getByText("ECONNRESET 42").closest("div")?.className).toContain("text-text-tertiary");
    expect(screen.getByText("Partial answer")).toBeTruthy();
  });

  it("shows the help link in the muted detail as a link, not as markdown", () => {
    renderTurn(baseMessage({ failed: true, errorKind: "context", error: "Too long. [More about this error](https://docs.draggy.org/error#context-too-long)" }));

    const link = screen.getByRole("link", { name: "More about this error" });
    expect(link.getAttribute("href")).toBe("https://docs.draggy.org/error#context-too-long");
    expect(screen.queryByText(/\[More about this error\]/)).toBeNull();
  });

  it("shows only the error text for an unknown kind", () => {
    renderTurn(baseMessage({ failed: true, errorKind: "unknown", error: "Something broke" }));

    expect(screen.getByText("Something broke")).toBeTruthy();
    expect(screen.queryByText(t("errorKindEngine"))).toBeNull();
  });

  it("retries through the regenerate handler", () => {
    const props = renderTurn(baseMessage({ failed: true, errorKind: "engine", error: "crash" }));

    fireEvent.click(screen.getByRole("button", { name: t("regenerateResponse") }));
    expect(props.onRegenerate).toHaveBeenCalledWith(0);
  });

});

describe("stopped and interrupted replies", () => {
  it("labels a stopped reply and continues it", () => {
    const props = renderTurn(baseMessage({ stopped: true }));

    expect(screen.getByText(t("replyStopped"))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("continueGenerating") }));
    expect(props.onResume).toHaveBeenCalledTimes(1);
  });

  it("labels an interrupted reply and resumes it", () => {
    const props = renderTurn(baseMessage({ interrupted: true }));

    expect(screen.getByText(t("replyInterrupted"))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("resumeReply") }));
    expect(props.onResume).toHaveBeenCalledTimes(1);
  });

  it("labels a reply cut at the length limit and continues it", () => {
    const props = renderTurn(baseMessage({ cut: true }));

    expect(screen.getByText(t("replyCutOff"))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("continueGenerating") }));
    expect(props.onResume).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["outputLimit", "replyOutputLimit"],
    ["contextFull", "replyContextFull"],
    ["repeating", "replyRepeating"],
  ] as const)("says that a reply was cut by %s and continues it", (ending, key) => {
    const props = renderTurn(baseMessage({ cut: true, ending }));

    expect(screen.getByText(t(key))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("continueGenerating") }));
    expect(props.onResume).toHaveBeenCalledTimes(1);
  });

  it("says that the model returned no answer, with nothing to continue", () => {
    renderTurn(baseMessage({ content: "", textContent: "", ending: "nothing" }));

    expect(screen.getByText(t("replyNothing"))).toBeTruthy();
    expect(screen.queryByRole("button", { name: t("continueGenerating") })).toBeNull();
  });

  it("labels a rewound cut reply as stopped and keeps the cut label on its old version", () => {
    const rewound = rewindCut([{ id: "u1", role: "user", content: "q" }, baseMessage({ cut: true })], 0)!;
    renderTurn(rewound[1]);
    expect(screen.getByText(t("replyStopped"))).toBeTruthy();
    expect(screen.queryByText(t("replyCutOff"))).toBeNull();

    cleanup();
    renderTurn(shownMessage(switchAt(rewound, 1, 0)[1]));
    expect(screen.getByText(t("replyCutOff"))).toBeTruthy();
  });
});

describe("steer steps", () => {
  it("renders a user note row with its text", () => {
    const steps: SearchStep[] = [
      { id: "s1", type: "steer", content: "Use metric units" },
    ];
    renderTurn(baseMessage(), {}, steps);

    expect(screen.getByText(t("steerNote"))).toBeTruthy();
    expect(screen.getByText("Use metric units")).toBeTruthy();
  });
});

describe("versions", () => {
  it("still shows the version counter and ignores the tail field", () => {
    const message = baseMessage({
      versions: [
        { content: "One", tail: [] },
        { content: "Two", tail: [] },
      ],
    });
    renderTurn(message, { totalVersions: 2, currentVersionIndex: 1 });

    expect(screen.getByText("2 / 2")).toBeTruthy();
  });
});

describe("research runs", () => {
  const run = {
    id: "run1", depth: "quick", startedAt: Date.now(), wallMs: 120_000, gathering: true,
    questions: [], sources: [], notes: [], hosts: [],
  };
  const live = (tool: string) =>
    ({ id: tool, type: "tool_call", tool, content: "", isComplete: false, liveArgs: { entries: [], invalid: false, complete: false } }) as SearchStep;

  it("hides the live calls the run row already reports", () => {
    const steps = [
      { id: "r", type: "research_run", content: "", isComplete: false, researchRun: run } as SearchStep,
      live("add_note"),
      live("read_url"),
      live("create_file"),
    ];
    renderTurn(baseMessage({ content: "" }), { live: true, isGenerating: true }, steps);
    expect(screen.getAllByTestId("live-args")).toHaveLength(1);
  });
});
