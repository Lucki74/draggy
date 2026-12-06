// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import ChatScreen from "../ChatScreen";
import { AnswerQuestionContext } from "../chat/questionContext";
import { defaultSettings } from "../app/settings";
import { registerOverlay, wholeWindow } from "../ui/overlays";
import type { ChatSession, SearchStep } from "../types";

afterEach(cleanup);

const question: SearchStep = {
  id: "q1",
  type: "question",
  content: "Question",
  isComplete: false,
  question: { id: "q1", text: "Which port?", options: [], multiple: false },
};

function mount(steps: SearchStep[]) {
  const chat: ChatSession = {
    id: "c1",
    title: "Chat",
    updatedAt: 0,
    isGenerating: true,
    messages: [
      { id: "m1", role: "user", content: "Set it up" },
      { id: "m2", role: "assistant", content: "", steps },
    ],
  };
  const answer = vi.fn();
  const stop = vi.fn();
  const noop = () => {};
  render(
    <AnswerQuestionContext.Provider value={answer}>
      <ChatScreen
        model="m"
        chat={chat}
        surface="chat"
        settings={defaultSettings}
        onPatchSettings={noop}
        onSendMessage={noop}
        onRegenerate={noop}
        onSwitchVersion={noop}
        onEditMessage={noop}
        onStopGeneration={stop}
        onContinueGeneration={noop}
        onSelectModel={noop}
        onOpenSettings={noop}
        onNewChat={noop}
      />
    </AnswerQuestionContext.Provider>,
  );
  return { answer, stop };
}

describe("Escape in a running turn", () => {
  it("skips a pending question and lets the turn go on", () => {
    const { answer, stop } = mount([question]);
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(answer).toHaveBeenCalledWith("q1", null);
    expect(stop).not.toHaveBeenCalled();
  });

  it("skips from inside the card's own text box too", () => {
    const { answer, stop } = mount([question]);
    const box = screen.getByRole("group", { name: "Question" }).querySelector("textarea, input")!;
    fireEvent.keyDown(box, { key: "Escape" });
    expect(answer).toHaveBeenCalledWith("q1", null);
    expect(stop).not.toHaveBeenCalled();
  });

  it("stops the turn when no question is waiting", () => {
    const { answer, stop } = mount([]);
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(stop).toHaveBeenCalledTimes(1);
    expect(answer).not.toHaveBeenCalled();
  });

  it("leaves both alone while a layer such as Settings is open on top", () => {
    const { answer, stop } = mount([question]);
    const close = registerOverlay(wholeWindow);
    fireEvent.keyDown(document.body, { key: "Escape" });
    close();
    expect(answer).not.toHaveBeenCalled();
    expect(stop).not.toHaveBeenCalled();
  });
});
