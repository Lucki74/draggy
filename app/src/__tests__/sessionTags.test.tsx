// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import Sidebar from "../app/Sidebar";
import { filterSessions, parseTags } from "../app/sessionView";
import { translations } from "../translations";
import type { ChatSession } from "../types";

afterEach(() => {
  cleanup();
  localStorage.clear();
});

const en = translations.en;
const session = (id: string, title: string, extra: Partial<ChatSession> = {}) =>
  ({ id, title, updatedAt: Date.now(), messages: [], workspaceId: "", isGenerating: false, ...extra }) as ChatSession;
const sessions = [session("s1", "Fix crash", { generation: { model: "alpha" } }), session("s2", "Plan trip", { workspaceId: "p2" })];

describe("session filters", () => {
  it("splits a tag line without blanks or repeats", () => {
    expect(parseTags(" Work, , work,urgent ")).toEqual(["Work", "urgent"]);
  });

  it("narrows by tag, model and project", () => {
    const ids = (list: ChatSession[]) => list.map((one) => one.id);
    expect(ids(filterSessions(sessions, { tag: "WORK" }, { s2: ["work"] }))).toEqual(["s2"]);
    expect(ids(filterSessions(sessions, { model: "alpha" }, {}))).toEqual(["s1"]);
    expect(ids(filterSessions(sessions, { project: "p1" }, {}, "p1"))).toEqual(["s1"]);
    expect(ids(filterSessions(sessions, {}, {}))).toEqual(["s1", "s2"]);
  });

  it("tags a chat, filters to the tag and saves the filter as a smart folder", () => {
    const noop = () => {};
    render(
      <Sidebar mode="chat" codeHome={false} activeWorkspaceId="" projects={[]} runningSessionIds={[]} sessions={sessions} t={(k) => en[k] || k}
        onSwitchMode={noop} onNewChat={noop} onNewProject={noop} onSelectChat={noop} onDeleteChat={noop} onOpenSettings={noop}
        onSelectWorkspace={noop} onRemoveWorkspace={noop} open onToggleOpen={noop} />,
    );
    fireEvent.contextMenu(screen.getByText("Fix crash"));
    fireEvent.click(screen.getByRole("menuitem", { name: en.sessionTagsEllipsis }));
    fireEvent.change(screen.getByRole("textbox", { name: en.sessionTags }), { target: { value: "work" } });
    fireEvent.click(screen.getByRole("button", { name: en.save }));

    const openFilter = () => {
      fireEvent.click(screen.getByRole("button", { name: en.filterSessions }));
      return screen.getByRole("menu");
    };
    fireEvent.click(within(openFilter()).getByRole("menuitemradio", { name: "work" }));
    expect(screen.queryByText("Plan trip")).toBeNull();
    expect(screen.getByText("Fix crash")).toBeTruthy();

    fireEvent.click(within(openFilter()).getByRole("menuitem", { name: en.smartFolderSave }));
    fireEvent.change(screen.getByRole("textbox", { name: en.smartFolderName }), { target: { value: "Job" } });
    fireEvent.click(screen.getByRole("button", { name: en.save }));
    fireEvent.click(within(openFilter()).getByRole("menuitem", { name: en.filterClear }));
    expect(screen.getByText("Plan trip")).toBeTruthy();
    fireEvent.click(within(openFilter()).getByRole("menuitem", { name: "Job" }));
    expect(screen.queryByText("Plan trip")).toBeNull();
  });
});
