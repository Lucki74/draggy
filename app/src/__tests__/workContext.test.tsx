// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import MessageItem from "../chat/MessageItem";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";
import { defaultSettings } from "../app/settings";
import { translations } from "../translations";
import type { Message } from "../types";

/** In a project, the composer says where the turn works. */

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("the project under the composer", () => {
  it("names the folder and branch, and both bring the files into view", () => {
    const onShow = vi.fn();
    render(<ComposerPreview workContext={{ folder: "draggy", branch: "ui-overhaul", onShow }} />);

    fireEvent.click(screen.getByRole("button", { name: "draggy" }));
    fireEvent.click(screen.getByRole("button", { name: "ui-overhaul" }));

    expect(onShow).toHaveBeenCalledTimes(2);
  });

  it("switches project or starts a new one from the folder chip", () => {
    const onSelectProject = vi.fn();
    const onNewProject = vi.fn();
    const projects = [
      { id: "a", name: "draggy" },
      { id: "b", name: "notes" },
    ];
    render(
      <ComposerPreview
        workContext={{ folder: "draggy", branch: null, onShow: vi.fn(), projects, activeProjectId: "a", onSelectProject, onNewProject }}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "draggy" }));
    fireEvent.click(screen.getByRole("button", { name: "notes" }));
    expect(onSelectProject).toHaveBeenCalledWith("b");

    fireEvent.click(screen.getByRole("button", { name: "draggy" }));
    fireEvent.click(screen.getByRole("button", { name: /new project/i }));
    expect(onNewProject).toHaveBeenCalledTimes(1);
  });

  it("leaves the branch out of a folder that is not a repository", () => {
    render(<ComposerPreview workContext={{ folder: "notes", branch: null, onShow: vi.fn() }} />);

    expect(screen.getByRole("button", { name: "notes" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "ui-overhaul" })).toBeNull();
  });
});

const edited: Message = {
  id: "a1",
  role: "assistant",
  content: "Fixed.",
  steps: [
    {
      id: "e1",
      type: "edit_file",
      content: "Edited **Viewer.tsx**",
      isComplete: true,
      filename: "Viewer.tsx",
      filepath: "C:/project/src/Viewer.tsx",
    },
  ],
};

const reply = () => (
  <MessageItem
    msg={edited}
    idx={1}
    isGenerating={false}
    isLast
    onRegenerate={() => {}}
    onSwitchVersion={() => {}}
    copiedIndex={null}
    copyToClipboard={() => {}}
    settings={{ ...defaultSettings, showMetrics: false }}
    onEditMessage={() => {}}
    onFork={() => {}}
  />
);

describe("the end of a reply that edited a file", () => {
  it("has no row of file chips, and keeps copy and branch", () => {
    render(reply());

    expect(screen.queryByRole("group", { name: "Files changed in this reply" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Viewer.tsx" })).toBeNull();
    expect(screen.getByRole("button", { name: translations.en.copyMessage })).toBeTruthy();
    expect(screen.getByRole("button", { name: translations.en.forkChat })).toBeTruthy();
  });
});
