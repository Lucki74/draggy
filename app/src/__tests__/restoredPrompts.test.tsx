// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, renderHook, screen, waitFor } from "@testing-library/react";
import { useSessions } from "../app/useSessions";
import ApprovalCard from "../chat/ApprovalCard";
import QuestionCard from "../chat/QuestionCard";
import { AnswerQuestionContext } from "../chat/questionContext";
import { buildResumeMessage } from "../agent/resume";
import { translations } from "../translations";
import type { ChatSession, SearchStep } from "../types";

/** The run that waited on these prompts died with the app, so after a restart nothing can take an
 * answer: the cards must read as closed, and Resume must tell the model the question went unanswered. */

const bridge = vi.hoisted(() => {
  const state = { stored: [] as ChatSession[] };
  (window as unknown as { draggy: unknown }).draggy = {
    db: {
      saveChat: async () => ({ success: true }),
      loadChats: async () => ({ success: true, chats: state.stored }),
      get: async () => ({ value: "done" }),
      set: async () => ({ success: true }),
    },
  };
  return state;
});

const t = (key: string) => translations.en[key] || key;

const approval: SearchStep = {
  id: "a1",
  type: "approval",
  content: "Needs your approval",
  isComplete: false,
  approval: { id: "a1", tool: "run_command", target: "rm notes.md", reason: "Deletes a file.", kind: "command", allows: ["rm"] },
};

const question: SearchStep = {
  id: "q1",
  type: "question",
  content: "Question",
  isComplete: false,
  question: { id: "q1", text: "Which database should I use?", options: ["SQLite", "Postgres"], multiple: false },
};

const closedMidPrompt = (step: SearchStep): ChatSession => ({
  id: "c1",
  title: "c1",
  updatedAt: 1,
  isGenerating: false,
  messages: [
    { id: "u1", role: "user", content: "tidy up" },
    { id: "r1", role: "assistant", content: "", steps: [step] },
  ],
});

async function restore(step: SearchStep) {
  bridge.stored = [closedMidPrompt(step)];
  const { result } = renderHook(() => useSessions());
  await waitFor(() => expect(result.current.hydrated).toBe(true));
  return result.current.sessions[0].messages[1].steps![0];
}

afterEach(cleanup);

describe("a prompt left waiting when Draggy closed", () => {
  it("shows the approval as closed, with no buttons that do nothing", async () => {
    const step = await restore(approval);
    render(<ApprovalCard step={step} t={t} onAnswer={vi.fn()} />);

    expect(screen.queryByRole("button", { name: /Allow once/ })).toBeNull();
    expect(screen.getByText("Declined")).toBeTruthy();
  });

  it("shows the question as closed, with no options that do nothing", async () => {
    const step = await restore(question);
    render(
      <AnswerQuestionContext.Provider value={vi.fn()}>
        <QuestionCard step={step} t={t} />
      </AnswerQuestionContext.Provider>,
    );

    expect(screen.queryByRole("radio", { name: /SQLite/ })).toBeNull();
    expect(screen.queryByRole("button", { name: "Skip" })).toBeNull();
    expect(screen.getByText("Skipped")).toBeTruthy();
  });

  it("closes an approval a helper agent was waiting on", async () => {
    const helper: SearchStep = {
      id: "s1",
      type: "subagent",
      content: "Helper",
      isComplete: false,
      subagent: { task: "tidy", label: "Helper", status: "running", readOnly: false, toolCount: 1, steps: [approval] },
    };
    const step = await restore(helper);

    expect(step.subagent?.steps[0].answer).toBe("no");
  });

  it("tells the model on Resume that the question was never answered", async () => {
    const step = await restore(question);

    expect(buildResumeMessage([step])).toContain("Which database should I use? No answer came");
  });

  it("tells the model on Resume that the call was never approved", async () => {
    const step = await restore(approval);

    expect(buildResumeMessage([step])).toContain("run_command (rm notes.md) was not given");
  });
});
