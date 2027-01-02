// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import QuestionCard from "../chat/QuestionCard";
import { AnswerQuestionContext } from "../chat/questionContext";
import { QueueCard } from "../chat/QueueCard";
import Sidebar from "../app/Sidebar";
import { CommandPalette } from "../ui/CommandPalette";
import PlanPanel from "../plan/PlanPanel";
import { parsePlan } from "../plan/plan";
import { composing } from "../ui/shortcuts";
import { translations } from "../translations";
import type { ChatSession, SearchStep, Workspace } from "../types";

/** An IME confirms a candidate with Enter (key code 229 in WebKit, isComposing elsewhere).
 * That Enter belongs to the IME, so no field may submit on it; a plain Enter still submits. */

const t = (key: string) => translations.en[key] || key;
const IME_ENTER = { key: "Enter", keyCode: 229 };
const PLAIN_ENTER = { key: "Enter" };

afterEach(cleanup);

describe("composing", () => {
  it("is true for key code 229 or an isComposing flag, and false for a plain Enter", () => {
    expect(composing({ keyCode: 229 })).toBe(true);
    expect(composing({ keyCode: 13, isComposing: true })).toBe(true);
    expect(composing({ keyCode: 13, nativeEvent: { isComposing: true } })).toBe(true);
    expect(composing({ keyCode: 13, isComposing: false, nativeEvent: { isComposing: false } })).toBe(false);
  });
});

describe("an IME Enter does not submit", () => {
  it("in a question card's answer field", () => {
    const answer = vi.fn();
    const step: SearchStep = {
      id: "q1",
      type: "question",
      content: "Question",
      isComplete: false,
      question: { id: "q1", text: "Which database?", options: [], multiple: false },
    };
    render(
      <AnswerQuestionContext.Provider value={answer}>
        <QuestionCard step={step} t={t} />
      </AnswerQuestionContext.Provider>,
    );
    const field = screen.getByRole("textbox", { name: "Which database?" });
    fireEvent.change(field, { target: { value: "日本" } });

    fireEvent.keyDown(field, IME_ENTER);
    expect(answer).not.toHaveBeenCalled();

    fireEvent.keyDown(field, PLAIN_ENTER);
    expect(answer).toHaveBeenCalledWith("q1", { choices: [], text: "日本" });
  });

  it("while editing a queued message", () => {
    const saveEdit = vi.fn();
    render(
      <QueueCard
        queue={[{ id: "m1", content: "hello" }]}
        editing={{ id: "m1", text: "hello" }}
        setEditing={() => {}}
        saveEdit={saveEdit}
        onMove={() => {}}
        onSendNow={() => {}}
        onRemove={() => {}}
        onClear={() => {}}
        t={t}
      />,
    );
    const field = screen.getByRole("textbox", { name: t("edit") });

    fireEvent.keyDown(field, IME_ENTER);
    expect(saveEdit).not.toHaveBeenCalled();

    fireEvent.keyDown(field, PLAIN_ENTER);
    expect(saveEdit).toHaveBeenCalledTimes(1);
  });

  it("while renaming a chat in the sidebar", () => {
    const onRenameChat = vi.fn();
    const session: ChatSession = { id: "s1", title: "First", updatedAt: Date.now(), messages: [], workspaceId: "w1", isGenerating: false };
    render(
      <Sidebar
        mode="chat"
        codeHome={false}
        activeWorkspaceId="w1"
        projects={[{ id: "w1", name: "draggy", rootPath: "D:/dev/draggy" } as Workspace]}
        runningSessionIds={[]}
        sessions={[session]}
        currentChatId="s1"
        t={t}
        onSwitchMode={() => {}}
        onNewChat={() => {}}
        onNewProject={() => {}}
        onSelectChat={() => {}}
        onDeleteChat={() => {}}
        onRenameChat={onRenameChat}
        onOpenSettings={() => {}}
        onSelectWorkspace={() => {}}
        onRemoveWorkspace={() => {}}
        open
        onToggleOpen={() => {}}
      />,
    );
    fireEvent.keyDown(screen.getByText("First").closest("button")!, { key: "F2" });
    const field = screen.getByRole("textbox", { name: "Rename" });
    fireEvent.change(field, { target: { value: "名前" } });

    fireEvent.keyDown(field, IME_ENTER);
    expect(onRenameChat).not.toHaveBeenCalled();

    fireEvent.keyDown(field, PLAIN_ENTER);
    expect(onRenameChat).toHaveBeenCalledWith("s1", "名前");
  });

  it("in the command palette", () => {
    const onSelect = vi.fn();
    const onClose = vi.fn();
    render(<CommandPalette open onClose={onClose} items={[{ id: "1", label: "Run test", category: "Actions", onSelect }]} t={t} />);

    fireEvent.keyDown(window, { key: "Enter", isComposing: true });
    fireEvent.keyDown(window, IME_ENTER);
    expect(onSelect).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();

    fireEvent.keyDown(window, PLAIN_ENTER);
    expect(onSelect).toHaveBeenCalledTimes(1);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("in the plan panel's add-step field", () => {
    const onChange = vi.fn();
    render(
      <PlanPanel chatId={null} items={parsePlan("[ ] Test it")} onChange={onChange} onContinue={() => {}} running={false} t={t} />,
    );
    const field = screen.getByRole("textbox", { name: t("addStep") });
    fireEvent.change(field, { target: { value: "手順" } });

    fireEvent.keyDown(field, IME_ENTER);
    expect(onChange).not.toHaveBeenCalled();

    fireEvent.keyDown(field, PLAIN_ENTER);
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange.mock.calls[0][0].map((item: { text: string }) => item.text)).toContain("手順");
  });
});
