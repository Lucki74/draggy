// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import Sidebar, { type SidebarProps } from "../app/Sidebar";
import { arrangeSessions } from "../app/sessionView";
import { translations } from "../translations";
import { escapeIsFree, registerOverlay } from "../ui/overlays";
import type { ChatSession, Workspace } from "../types";

/** The session list works from the keyboard, and deleting asks first. */

afterEach(cleanup);

const now = Date.now();
let sessionOffset = 0;
const session = (id: string, title: string, extra: Partial<ChatSession> = {}): ChatSession => ({
  id,
  title,
  updatedAt: now - (sessionOffset += 1000),
  messages: [],
  workspaceId: "w1",
  isGenerating: false,
  ...extra,
});

const sessions = [session("s1", "First"), session("s2", "Second", { unread: true }), session("s3", "Third")];

const show = (props: Partial<SidebarProps> = {}) =>
  render(
    <Sidebar
      mode="chat"
      codeHome={false}
      activeWorkspaceId="w1"
      projects={[{ id: "w1", name: "draggy", rootPath: "D:/dev/draggy" } as Workspace]}
      runningSessionIds={["s3"]}
      sessions={sessions}
      currentChatId="s1"
      t={(key) => translations.en[key] || key}
      onSwitchMode={() => {}}
      onNewChat={() => {}}
      onNewProject={() => {}}
      onSelectChat={() => {}}
      onDeleteChat={() => {}}
      onRenameChat={() => {}}
      onOpenSettings={() => {}}
      onSelectWorkspace={() => {}}
      onRemoveWorkspace={() => {}}
      open
      onToggleOpen={() => {}}
      {...props}
    />,
  );

const row = (title: string) => screen.getByText(title).closest("button") as HTMLButtonElement;

describe("the session list", () => {
  it("has one tab stop and moves with the arrow keys", () => {
    show();
    expect([row("First"), row("Second"), row("Third")].map((button) => button.tabIndex)).toEqual([0, -1, -1]);

    row("First").focus();
    fireEvent.keyDown(row("First"), { key: "ArrowDown" });
    expect(document.activeElement).toBe(row("Second"));

    fireEvent.keyDown(row("Second"), { key: "End" });
    expect(document.activeElement).toBe(row("Third"));
    expect(row("Third").tabIndex).toBe(0);
  });

  it("opens the chat above or below with Alt and an arrow, unless a field with text has the keys", () => {
    const onSelectChat = vi.fn();
    show({ currentChatId: "s2", onSelectChat });

    fireEvent.keyDown(row("Second"), { key: "ArrowUp", altKey: true });
    fireEvent.keyDown(document.body, { key: "ArrowDown", altKey: true });
    expect(onSelectChat.mock.calls).toEqual([["s1"], ["s3"]]);

    const field = document.body.appendChild(document.createElement("textarea"));
    field.value = "a draft";
    fireEvent.keyDown(field, { key: "ArrowUp", altKey: true });
    expect(onSelectChat).toHaveBeenCalledTimes(2);
    field.remove();
  });

  it("goes on through the chats from a message box with text in it, and not from a list that is open there", () => {
    const onSelectChat = vi.fn();
    show({ currentChatId: "s2", onSelectChat });
    const box = document.body.appendChild(document.createElement("textarea"));
    box.dataset.chatBox = "";
    box.value = "a draft";
    expect(fireEvent.keyDown(box, { key: "ArrowDown", altKey: true })).toBe(false);
    expect(onSelectChat.mock.calls).toEqual([["s3"]]);

    box.addEventListener("keydown", (event) => event.preventDefault(), { once: true });
    fireEvent.keyDown(box, { key: "ArrowDown", altKey: true });
    fireEvent.keyDown(box, { key: "ArrowDown", altKey: true, isComposing: true });
    expect(onSelectChat).toHaveBeenCalledTimes(1);
    box.remove();
  });

  it("leaves Alt and an arrow alone in the settings and under a dialog", () => {
    const onSelectChat = vi.fn();
    show({ covered: true, currentChatId: "s2", onSelectChat });
    fireEvent.keyDown(document.body, { key: "ArrowDown", altKey: true });
    cleanup();

    show({ currentChatId: "s2", onSelectChat });
    const close = registerOverlay(() => null, () => document.body);
    fireEvent.keyDown(document.body, { key: "ArrowDown", altKey: true });
    expect(onSelectChat).not.toHaveBeenCalled();

    close();
    fireEvent.keyDown(document.body, { key: "ArrowDown", altKey: true });
    expect(onSelectChat.mock.calls).toEqual([["s3"]]);
  });

  it("names the status marks", () => {
    show();
    expect(screen.getByRole("img", { name: "Unread" })).toBeTruthy();
    expect(screen.getByRole("img", { name: "Working" })).toBeTruthy();
  });

  it("says a running chat needs approval while it waits for the user", () => {
    const messages = [{ id: "a1", role: "assistant", content: "", steps: [{ id: "p1", type: "approval", content: "", isComplete: false }] }];
    const waiting = session("s4", "Waiting", { messages: messages as ChatSession["messages"] });
    show({ sessions: [waiting], runningSessionIds: ["s4"] });

    expect(screen.getByRole("img", { name: "Needs your approval" })).toBeTruthy();
    expect(screen.queryByRole("img", { name: "Working" })).toBeNull();

    const sections = arrangeSessions({ sessions: [waiting], groupBy: "status", sortBy: "activity", groups: [], assignments: {}, runningIds: ["s4"], t: (key) => key });
    expect(sections.map((section) => section.id)).toEqual(["approval"]);
  });

  it("renames with F2", () => {
    const onRenameChat = vi.fn();
    show({ onRenameChat });

    fireEvent.keyDown(row("Second"), { key: "F2" });
    const field = screen.getByRole("textbox", { name: "Rename" });
    fireEvent.change(field, { target: { value: "Renamed" } });
    fireEvent.keyDown(field, { key: "Enter" });

    expect(onRenameChat).toHaveBeenCalledWith("s2", "Renamed");
  });

  it("asks before deleting, from the Delete key or the right-click menu", () => {
    const onDeleteChat = vi.fn();
    show({ onDeleteChat });

    fireEvent.keyDown(row("First"), { key: "Delete" });
    expect(screen.getByRole("dialog", { name: "Delete this chat?" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onDeleteChat).not.toHaveBeenCalled();

    fireEvent.contextMenu(row("Third"));
    fireEvent.click(screen.getByRole("menuitem", { name: /Delete/ }));
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    expect(onDeleteChat).toHaveBeenCalledWith(expect.anything(), "s3");
  });
});

describe("renaming with the keyboard", () => {
  const rename = (title: string, key: "Enter" | "Escape", to: string) => {
    fireEvent.keyDown(row(title), { key: "F2" });
    const field = screen.getByRole("textbox", { name: "Rename" });
    fireEvent.change(field, { target: { value: to } });
    return fireEvent.keyDown(field, { key });
  };

  it("saves the next name after one was cancelled", () => {
    const onRenameChat = vi.fn();
    show({ onRenameChat });
    rename("Second", "Escape", "Dropped");
    expect(onRenameChat).not.toHaveBeenCalled();
    rename("Second", "Enter", "Kept");
    expect(onRenameChat).toHaveBeenCalledWith("s2", "Kept");
  });

  it.each(["Enter", "Escape"] as const)("goes back to the chat's row after %s, without pressing it", (key) => {
    show();
    // fireEvent returns false once the default is prevented. A browser would click the row otherwise.
    expect(rename("Second", key, "Other")).toBe(false);
    expect(document.activeElement).toBe(row("Second"));
  });

  it("leaves the focus where a click put it", () => {
    show();
    fireEvent.keyDown(row("Second"), { key: "F2" });
    act(() => row("Third").focus());
    expect(screen.queryByRole("textbox", { name: "Rename" })).toBeNull();
    expect(document.activeElement).toBe(row("Third"));
  });
});

describe("a chat's actions button", () => {
  it("shows itself while it has the focus, and the arrow keys go on from it", () => {
    show();
    act(() => row("Second").focus());
    fireEvent.keyDown(row("Second"), { key: "F10", shiftKey: true });
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    const button = document.activeElement as HTMLElement;
    expect(button.getAttribute("aria-label")).toBe("Session actions");
    expect(button.className).toContain("focus-visible:opacity-100");
    fireEvent.keyDown(button, { key: "ArrowDown" });
    expect(document.activeElement).toBe(row("Third"));
  });
});

describe("the sidebar's edge", () => {
  it("moves with the arrow keys, Home and End, and stays within its limits", () => {
    localStorage.removeItem("draggy_sidebar_width");
    show();
    const edge = screen.getByRole("separator", { name: "Resize pane" });
    expect(edge.tabIndex).toBe(0);
    const widthAfter = (key: string) => {
      fireEvent.keyDown(edge, { key });
      return Number(edge.getAttribute("aria-valuenow"));
    };
    expect(widthAfter("ArrowRight")).toBe(280);
    expect(widthAfter("ArrowLeft")).toBe(264);
    expect(widthAfter("End")).toBe(360);
    expect(widthAfter("ArrowRight")).toBe(360);
    expect(widthAfter("Home")).toBe(220);
    expect(localStorage.getItem("draggy_sidebar_width")).toBe("220");
    expect(document.documentElement.style.getPropertyValue("--sidebar-width")).toBe("220px");
    localStorage.removeItem("draggy_sidebar_width");
  });
});

describe("the focus after something is gone", () => {
  const groups = [{ id: "g1", name: "Work" }, { id: "g2", name: "Later" }];
  const grouped = (assignments: Record<string, string>) =>
    localStorage.setItem("draggy_session_view_chat", JSON.stringify({ groupBy: "custom", sortBy: "activity", groups, assignments }));
  afterEach(() => localStorage.removeItem("draggy_session_view_chat"));

  const press = (button: HTMLElement) => {
    act(() => button.focus());
    fireEvent.click(button);
  };

  it("goes to the first chat of a deleted group", () => {
    grouped({ s2: "g1" });
    show();
    press(screen.getByRole("button", { name: "Delete group Work" }));
    press(screen.getByRole("button", { name: "Delete" }));
    expect(document.activeElement).toBe(row("Second"));
  });

  it("stays in the sidebar after an empty group", () => {
    grouped({});
    const { unmount } = show();
    press(screen.getByRole("button", { name: "Delete group Later" }));
    expect(document.activeElement).toBe(row("First"));
    unmount();
    show({ sessions: [] });
    press(screen.getByRole("button", { name: "Delete group Work" }));
    expect(document.querySelector("aside")?.contains(document.activeElement)).toBe(true);
  });

  it("goes to the chat below a deleted one", () => {
    show();
    act(() => row("First").focus());
    fireEvent.keyDown(row("First"), { key: "Delete" });
    press(screen.getByRole("button", { name: "Delete" }));
    expect(document.activeElement).toBe(row("Second"));
  });

  const askNewGroup = () => {
    grouped({ s1: "g1" });
    show();
    fireEvent.contextMenu(row("Second"));
    fireEvent.click(screen.getByRole("menuitem", { name: /Move to group/ }));
    press(screen.getByRole("button", { name: "New group" }));
    return screen.getByRole("textbox", { name: "Group name" });
  };

  it("goes back to the chat after a new group, without pressing it", () => {
    const field = askNewGroup();
    fireEvent.change(field, { target: { value: "Reading" } });
    expect(fireEvent.keyDown(field, { key: "Enter" })).toBe(false);
    expect(screen.getByText("Reading")).toBeTruthy();
    expect(document.activeElement).toBe(row("Second"));
  });

  it("goes back to the chat when no group was made", () => {
    fireEvent.keyDown(askNewGroup(), { key: "Escape" });
    expect(document.activeElement).toBe(row("Second"));
  });

  it("follows a chat into the group it was moved to", () => {
    grouped({ s1: "g1" });
    show();
    fireEvent.contextMenu(row("Second"));
    fireEvent.click(screen.getByRole("menuitem", { name: /Move to group/ }));
    press(screen.getByRole("button", { name: "Work" }));
    expect(document.activeElement).toBe(row("Second"));
  });
});

describe("deleting a group", () => {
  it("asks while the group holds chats, and not for an empty one", () => {
    const groups = [{ id: "g1", name: "Work" }, { id: "g2", name: "Later" }];
    localStorage.setItem("draggy_session_view_chat", JSON.stringify({ groupBy: "custom", sortBy: "activity", groups, assignments: { s1: "g1" } }));
    show();
    const group = () => screen.getByRole("button", { name: "Delete group Work" });
    fireEvent.click(group());
    expect(screen.getByRole("dialog", { name: "Delete Work?" })).toBeTruthy();
    fireEvent.click(screen.getByText("Cancel"));
    expect(group()).toBeTruthy();
    fireEvent.click(group());
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    expect(screen.queryByRole("button", { name: "Delete group Work" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Delete group Later" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.queryByRole("button", { name: "Delete group Later" })).toBeNull();
    localStorage.removeItem("draggy_session_view_chat");
  });
});

describe("the closed sidebar", () => {
  it("drops out of the tab order", () => {
    const { container, unmount } = show({ open: false });
    expect(container.querySelector("aside")?.hasAttribute("inert")).toBe(true);
    unmount();
    expect(show({ covered: true }).container.querySelector("aside")?.hasAttribute("inert")).toBe(true);
  });
});

describe("an empty list", () => {
  it("offers New when there are no sessions", () => {
    show({ sessions: [] });
    expect(screen.getByText("No chats yet")).toBeTruthy();
  });

  it.each(["chat", "code"] as const)("never says in %s that there are none while they are still being read", (mode) => {
    show({ mode, sessions: [], loading: true });
    expect(screen.queryByText("No chats yet")).toBeNull();
    expect(screen.getByText("Loading...")).toBeTruthy();
  });
});

describe("the code view menu", () => {
  it("offers Group by and Sort by, and groups by none without headings", () => {
    show({ mode: "code" });
    fireEvent.click(screen.getByRole("button", { name: "View options" }));
    expect(screen.getByRole("menuitem", { name: /Group by/ })).toBeTruthy();
    fireEvent.click(screen.getByRole("menuitem", { name: /Sort by/ }));
    expect(screen.getByRole("menuitemradio", { name: "Title" })).toBeTruthy();
  });

  const item = (name: RegExp) => screen.getByRole("menuitem", { name });
  const focused = () => document.activeElement?.textContent;
  const press = (key: string) => fireEvent.keyDown(document.activeElement!, { key });
  const openMenu = () => {
    localStorage.removeItem("draggy_session_view");
    show({ mode: "code" });
    fireEvent.click(screen.getByRole("button", { name: "View options" }));
  };

  it("goes into the side menu with Enter, onto the current choice", () => {
    openMenu();
    act(() => item(/Sort by/).focus());
    // Enter on a button arrives as a click that counts no presses.
    fireEvent.click(item(/Sort by/), { detail: 0 });
    expect(focused()).toBe("Last activity");
    press("ArrowDown");
    expect(focused()).toBe("Title");
    fireEvent.click(document.activeElement!, { detail: 0 });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "View options" }));

    fireEvent.click(document.activeElement!);
    act(() => item(/Sort by/).focus());
    fireEvent.click(item(/Sort by/), { detail: 0 });
    expect(focused()).toBe("Title");
  });

  it("leaves the focus on the row for a mouse", () => {
    openMenu();
    act(() => item(/Sort by/).focus());
    fireEvent.click(item(/Sort by/), { detail: 1 });
    expect(document.activeElement).toBe(item(/Sort by/));
  });

  it("goes in with ArrowRight and back with ArrowLeft, also after the mouse showed the other one", () => {
    openMenu();
    act(() => item(/Sort by/).focus());
    fireEvent.mouseEnter(item(/Group by/));
    press("ArrowRight");
    expect(focused()).toBe("Last activity");
    press("ArrowRight");
    expect(focused()).toBe("Last activity");
    press("ArrowLeft");
    expect(document.activeElement).toBe(item(/Sort by/));
    press("ArrowUp");
    expect(document.activeElement).toBe(item(/Group by/));
  });

  it("swaps the two arrows in a right-to-left layout", () => {
    openMenu();
    act(() => item(/Sort by/).focus());
    // Set on both menus, since jsdom does not hand it down from the page.
    for (const menu of screen.getAllByRole("menu")) menu.style.direction = "rtl";
    press("ArrowRight");
    expect(document.activeElement).toBe(item(/Sort by/));
    press("ArrowLeft");
    expect(focused()).toBe("Last activity");
    press("ArrowRight");
    expect(document.activeElement).toBe(item(/Sort by/));
  });

  it("goes back one step for each Escape, and never stops a running answer", () => {
    const stop = vi.fn();
    const onKey = (event: KeyboardEvent) => void (event.key === "Escape" && escapeIsFree(event) && stop());
    document.addEventListener("keydown", onKey);
    try {
      openMenu();
      act(() => item(/Sort by/).focus());
      press("ArrowRight");
      press("Escape");
      expect(document.activeElement).toBe(item(/Sort by/));
      press("Escape");
      expect(screen.queryByRole("menu")).toBeNull();
      expect(document.activeElement).toBe(screen.getByRole("button", { name: "View options" }));
      expect(stop).not.toHaveBeenCalled();
      press("Escape");
      expect(stop).toHaveBeenCalledTimes(1);
    } finally {
      document.removeEventListener("keydown", onKey);
    }
  });
});
