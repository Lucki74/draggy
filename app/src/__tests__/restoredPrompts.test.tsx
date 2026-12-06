// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, renderHook, screen, waitFor } from "@testing-library/react";
import { useSessions } from "../app/useSessions";
import ApprovalCard from "../chat/ApprovalCard";
import QuestionCard from "../chat/QuestionCard";
import { AnswerQuestionContext } from "../chat/questionContext";
import { buildResumeMessage } from "../agent/resume";
import { switchAt } from "../agent/turnHistory";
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

async function load(session: ChatSession) {
  bridge.stored = [session];
  const { result } = renderHook(() => useSessions());
  await waitFor(() => expect(result.current.hydrated).toBe(true));
  return result.current.sessions[0];
}

async function restore(step: SearchStep) {
  return (await load(closedMidPrompt(step))).messages[1].steps![0];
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

  it("closes an approval in a helper an older build already stopped", async () => {
    const helper: SearchStep = {
      id: "s1",
      type: "subagent",
      content: "Helper",
      isComplete: true,
      subagent: { task: "tidy", label: "Helper", status: "stopped", readOnly: false, toolCount: 1, steps: [{ ...approval, isComplete: true }] },
    };
    const step = await restore(helper);

    expect(step.subagent?.steps[0].answer).toBe("no");
  });

  it("still offers Resume on the reply the prompt cut short", async () => {
    const reply = (await load(closedMidPrompt(approval))).messages[1];

    expect(reply.interrupted).toBe(true);
  });

  it("closes a question in an earlier reply the user chatted past", async () => {
    const session = closedMidPrompt({ ...question, isComplete: true });
    session.messages.push({ id: "u2", role: "user", content: "never mind" }, { id: "r2", role: "assistant", content: "Fine." });
    const step = (await load(session)).messages[1].steps![0];

    expect(step.reply).toBe("cancelled");
  });

  it("closes an approval in an older version of the reply", async () => {
    const session = closedMidPrompt(approval);
    session.messages[1] = { id: "r1", role: "assistant", content: "Done.", versions: [{ content: "", steps: [approval] }] };
    const step = (await load(session)).messages[1].versions![0].steps![0];

    expect(step.answer).toBe("no");
    expect(step.isComplete).toBe(true);
  });

  it("closes a question in the conversation stashed behind an older wording", async () => {
    const session = closedMidPrompt(question);
    session.messages = [
      { id: "u1", role: "user", content: "tidy up", versions: [{ content: "clean up", tail: [{ id: "r0", role: "assistant", content: "", steps: [question] }] }] },
      { id: "r1", role: "assistant", content: "Done." },
    ];
    const loaded = await load(session);
    const restored = switchAt(loaded.messages, 0, 0)[1].steps![0];

    expect(restored.reply).toBe("cancelled");
    expect(loaded.messages[1].interrupted).toBeUndefined();
  });

  it("closes prompts in a stashed conversation and in the ones stashed inside it", async () => {
    const session = closedMidPrompt(approval);
    const nested = { id: "u0", role: "user" as const, content: "older", versions: [{ content: "oldest", tail: [{ id: "r00", role: "assistant" as const, content: "", steps: [question] }] }] };
    session.messages = [
      { id: "u1", role: "user", content: "tidy up" },
      { id: "r1", role: "assistant", content: "Done.", tail: [{ id: "r0", role: "assistant", content: "", steps: [approval] }, nested] },
    ];
    const reply = (await load(session)).messages[1];

    expect(reply.tail![0].steps![0].answer).toBe("no");
    expect(reply.tail![1].versions![0].tail![0].steps![0].reply).toBe("cancelled");
    expect(reply.interrupted).toBeUndefined();
  });

  it("tells the model on Resume that the question was never answered", async () => {
    const step = await restore({ ...question, question: { ...question.question!, more: [{ text: "Which port", options: [], multiple: false }] } });

    expect(buildResumeMessage([step])).toContain('The user did not answer "Which database should I use?" and "Which port".');
  });

  it("tells the model on Resume that the call was never approved", async () => {
    const step = await restore(approval);

    expect(buildResumeMessage([step])).toContain("run_command (rm notes.md) was not given");
  });
});
