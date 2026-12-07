// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen, within } from "@testing-library/react";
import SettingsPage from "../settings/SettingsPage";
import { defaultSettings } from "../app/settings";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import type { SettingsTab } from "../settings/pages";
import type { Workspace } from "../types";

/** Settings in three groups. Extensions belong to the app, Code's preferences write Code's fields,
 * and nothing that deletes asks nothing first. */

const project: Workspace = {
  id: "weather",
  name: "weather-cli",
  kind: "project",
  rootPath: "C:\\projects\\weather-cli",
  permissionMode: "acceptEdits",
  settings: {},
  grants: [{ tool: "run_command", target: "npm test" }],
  createdAt: 0,
  updatedAt: 0,
};

function renderSettings(tab: SettingsTab, overrides: Record<string, unknown> = {}) {
  const handlers = {
    onUpdate: vi.fn(),
    onRemoveProject: vi.fn(),
    onSetPermissionMode: vi.fn(),
    onRevokeGrant: vi.fn(),
    onClearChats: vi.fn(),
    onClearSessions: vi.fn(),
  };

  render(
    <SettingsPage
      settings={{ ...defaultSettings, modelName: "qwen3:8b" }}
      chatModel="qwen3:8b"
      request={{ tab, id: 0 }}
      onSelectChatModel={() => {}}
      projects={[project]}
      activeProjectId="weather"
      onAddProject={async () => null}
      onRenameProject={() => {}}
      onEditProjectMemory={() => {}}
      {...handlers}
      {...overrides}
    />,
  );

  return handlers;
}

beforeEach(() => {
  installFakeDraggyApi();
});

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
});

describe("the settings menu", () => {
  it("groups its pages under App, Chat and Code, with Extensions under App", () => {
    renderSettings("general");

    const menu = screen.getByRole("navigation", { name: "Settings" });
    const groups = [...menu.querySelectorAll(":scope > div")].map((group) => ({
      title: group.querySelector("p")?.textContent,
      pages: [...group.querySelectorAll("button")].map((button) => button.textContent),
    }));

    expect(groups.map((group) => group.title)).toEqual(["App", "Chat", "Code"]);
    expect(groups[0].pages).toContain("Extensions");
    expect(groups[1].pages).not.toContain("Extensions");
    expect(groups[2].pages).toEqual(["Preferences", "Projects", "Hooks", "Routines", "Permissions"]);
  });

  it("moves to the page a later request names", async () => {
    const view = render(
      <SettingsPage
        settings={defaultSettings}
        chatModel="qwen3:8b"
        request={{ tab: "general", id: 0 }}
        onUpdate={() => {}}
        onSelectChatModel={() => {}}
        projects={[]}
        activeProjectId={null}
        onAddProject={async () => null}
        onRenameProject={() => {}}
        onSetPermissionMode={() => {}}
        onRevokeGrant={() => {}}
        onRemoveProject={() => {}}
        onEditProjectMemory={() => {}}
        onClearChats={() => {}}
        onClearSessions={() => {}}
      />,
    );

    view.rerender(
      <SettingsPage
        settings={defaultSettings}
        chatModel="qwen3:8b"
        request={{ tab: "diagnostics", id: 1 }}
        onUpdate={() => {}}
        onSelectChatModel={() => {}}
        projects={[]}
        activeProjectId={null}
        onAddProject={async () => null}
        onRenameProject={() => {}}
        onSetPermissionMode={() => {}}
        onRevokeGrant={() => {}}
        onRemoveProject={() => {}}
        onEditProjectMemory={() => {}}
        onClearChats={() => {}}
        onClearSessions={() => {}}
      />,
    );

    expect(await screen.findByRole("heading", { name: "Diagnostics" })).toBeTruthy();
  });

  it("shows the build number on the Updates page, not General", async () => {
    renderSettings("updates");

    const menu = screen.getByRole("navigation", { name: "Settings" });
    const allButtons = [...menu.querySelectorAll("button")].map((b) => b.textContent);
    expect(allButtons).toContain("Updates");

    expect(screen.getByText("Versions")).toBeTruthy();
    expect((await screen.findAllByText("v1.2.4")).length).toBeGreaterThan(0);
  });
});

describe("the command line tool row", () => {
  type State = import("../types").CliLinkState;
  const at = (
    link: State["link"],
    more: Partial<State> = {},
    linkPath = "/usr/local/bin/draggy",
  ): State => ({
    link,
    target: null,
    blocked: null,
    error: null,
    notOnPath: false,
    linkPath,
    ...more,
  });

  /** Main is answering (macOS or AppImage): `now` is what is on disk, and each button press
   * leaves the next of `after` there. */
  function serve(now: State, ...after: State[]) {
    const calls: string[] = [];
    const press = (call: string) => {
      calls.push(call);
      now = after.shift() ?? now;
      return now;
    };
    (window as unknown as { draggy: Record<string, unknown> }).draggy.cliLink = {
      state: async () => now,
      install: async (prompt: string) => press(`install: ${prompt}`),
      remove: async (prompt: string) => press(`remove: ${prompt}`),
    };
    return calls;
  }

  const buttons = () =>
    screen
      .getByText("Command line tool")
      .closest("div.flex-col")!
      .querySelectorAll("button");

  it("is not there on Windows and Linux .deb/.rpm", async () => {
    renderSettings("general");
    await screen.findByText("Run setup again");
    expect(screen.queryByText("Command line tool")).toBeNull();
  });

  it("installs through the prompt, then offers Remove from what main read again", async () => {
    const calls = serve(at("missing"), at("linked"), at("missing"));
    renderSettings("general");

    const install = await screen.findByRole("button", { name: "Install" });
    await act(async () => install.click());
    expect(calls).toEqual(["install: Draggy wants to add the draggy command to /usr/local/bin."]);
    expect(screen.queryByRole("button", { name: "Install" })).toBeNull();

    await act(async () => screen.getByRole("button", { name: "Remove" }).click());
    expect(calls[1]).toBe("remove: Draggy wants to remove the draggy command from /usr/local/bin.");
    expect(await screen.findByRole("button", { name: "Install" })).toBeTruthy();
  });

  it("stays as it was when the prompt is cancelled", async () => {
    serve(at("missing"), at("missing"));
    renderSettings("general");
    const install = await screen.findByRole("button", { name: "Install" });
    await act(async () => install.click());
    expect(screen.getByRole("button", { name: "Install" })).toBeTruthy();
    expect(buttons()).toHaveLength(1);
  });

  it("offers repair and Remove for a link to another Draggy", async () => {
    serve(at("stale", { target: "/Users/me/Downloads/Draggy.app/Contents/MacOS/draggy" }));
    renderSettings("general");
    expect(await screen.findByRole("button", { name: "Install" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Remove" })).toBeTruthy();
    expect(
      screen.getByText(
        "/usr/local/bin/draggy leads to another copy of Draggy: /Users/me/Downloads/Draggy.app/Contents/MacOS/draggy",
      ),
    ).toBeTruthy();
  });

  it("leaves a file that is not Draggy's alone and says what is there", async () => {
    serve(at("taken", { target: "/opt/homebrew/bin/draggy" }));
    renderSettings("general");
    expect(
      await screen.findByText(
        "/usr/local/bin/draggy already links to /opt/homebrew/bin/draggy.",
      ),
    ).toBeTruthy();
    expect(buttons()).toHaveLength(0);
  });

  it("refuses to link a translocated app and says how to fix it", async () => {
    serve(at("missing", { blocked: "translocated" }));
    renderSettings("general");
    expect(await screen.findByText(/Move Draggy to Applications/)).toBeTruthy();
    expect(buttons()).toHaveLength(0);
  });

  it("shows why a change failed", async () => {
    serve(at("missing"), at("missing", { error: "The command exited with a non-zero status. (1)" }));
    renderSettings("general");
    const install = await screen.findByRole("button", { name: "Install" });
    await act(async () => install.click());
    expect(screen.getByText(/The link was not changed: The command exited/)).toBeTruthy();
  });

  it("labels the row with the AppImage's link path and asks for a fresh login when needed", async () => {
    serve(
      at("missing", {}, "/home/me/.local/bin/draggy"),
      at("linked", { notOnPath: true }, "/home/me/.local/bin/draggy"),
    );
    renderSettings("general");
    const install = await screen.findByRole("button", { name: "Install" });
    await act(async () => install.click());
    expect(
      await screen.findByText(
        "The link is in place, but its folder is not on your PATH yet. Sign out and back in, then open a new terminal.",
      ),
    ).toBeTruthy();
  });

  it("names the AppImage link path when another file is in the way", async () => {
    serve(
      at(
        "taken",
        { target: "/opt/other/bin/draggy" },
        "/home/me/.local/bin/draggy",
      ),
    );
    renderSettings("general");
    expect(
      await screen.findByText(
        "/home/me/.local/bin/draggy already links to /opt/other/bin/draggy.",
      ),
    ).toBeTruthy();
    expect(buttons()).toHaveLength(0);
  });
});

describe("Chat's preferences", () => {
  it("defaults browser actions to on, without an off-by-default hint", async () => {
    const { onUpdate } = renderSettings("chat");

    const toggle = screen.getByRole("switch", { name: "Browser actions" });
    expect(toggle.getAttribute("aria-checked")).toBe("true");

    const description = screen.getByText(/hover, drag, scroll/i);
    expect(description.textContent).not.toMatch(/off by default/i);
    expect(description.textContent).not.toMatch(/on by default/i);

    await act(async () => toggle.click());
    expect(onUpdate).toHaveBeenCalledWith({ browserActions: false });
  });
});

describe("Code's preferences", () => {
  it("writes thinking to Code's own field", async () => {
    const { onUpdate } = renderSettings("code");

    const thinking = screen.getByRole("radiogroup", { name: "Thinking" });
    await act(async () => within(thinking).getByRole("radio", { name: "High" }).click());

    expect(onUpdate).toHaveBeenCalledWith({ codeDefaultEffort: "high", codeEffort: "high" });
  });
});

describe("a project's settings", () => {
  it("has permissions, and no extensions or library of its own", () => {
    renderSettings("projects");

    expect(screen.getByRole("radiogroup", { name: "Permissions" })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "Extensions" })).toBeNull();
    // The project folder is what Code searches, so it has no library to index.
    expect(screen.queryByRole("heading", { name: "Library" })).toBeNull();
  });

  it("changes the permission mode of that project", async () => {
    const { onSetPermissionMode } = renderSettings("projects");

    await act(async () => screen.getByRole("radio", { name: /plan only/i }).click());

    expect(onSetPermissionMode).toHaveBeenCalledWith("weather", "plan");
  });

  it("asks before removing a project", async () => {
    const { onRemoveProject } = renderSettings("projects");

    await act(async () => screen.getByRole("button", { name: "Remove project" }).click());
    expect(onRemoveProject).not.toHaveBeenCalled();

    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText(/sessions are deleted/i)).toBeTruthy();

    await act(async () => within(dialog).getByRole("button", { name: "Remove project" }).click());
    expect(onRemoveProject).toHaveBeenCalledWith("weather");
  });
});

describe("what a project always allows", () => {
  it("lists it, and takes it back", async () => {
    const { onRevokeGrant } = renderSettings("projects");

    expect(screen.getByText("npm test")).toBeTruthy();
    await act(async () => screen.getByRole("button", { name: "Remove npm test" }).click());

    expect(onRevokeGrant).toHaveBeenCalledWith("weather", { tool: "run_command", target: "npm test" });
  });

  it("lists every project's on the Permissions page, and takes it back there too", async () => {
    const { onRevokeGrant } = renderSettings("permissions");

    expect(screen.getByText("weather-cli")).toBeTruthy();
    await act(async () => screen.getByRole("button", { name: "Remove npm test" }).click());

    expect(onRevokeGrant).toHaveBeenCalledWith("weather", { tool: "run_command", target: "npm test" });
  });
});

describe("erasing data", () => {
  it("clears Chat's history alone, and only once confirmed", async () => {
    const { onClearChats, onClearSessions } = renderSettings("data");

    // The erase rows run Chat first, then Code.
    const [chatDelete] = screen.getAllByRole("button", { name: "Delete" });
    await act(async () => chatDelete.click());
    expect(onClearChats).not.toHaveBeenCalled();

    await act(async () =>
      within(screen.getByRole("dialog")).getByRole("button", { name: "Delete" }).click(),
    );

    expect(onClearChats).toHaveBeenCalledTimes(1);
    expect(onClearSessions).not.toHaveBeenCalled();
  });
});

describe("context window settings", () => {
  it("offers Automatic, Max, and bucket sizes", async () => {
    const { onUpdate } = renderSettings("models");

    const trigger = screen.getByRole("button", { name: "Context window" });
    await act(async () => trigger.click());

    const options = screen.getAllByRole("option");
    const optionLabels = options.map((opt) => opt.textContent?.trim());

    expect(optionLabels[0]).toBe("Automatic");
    expect(optionLabels[1]).toBe("Max");
    expect(optionLabels).toContain("32k");

    await act(async () => {
      const maxOption = options.find((opt) => opt.textContent?.includes("Max"));
      maxOption?.click();
    });
    expect(onUpdate).toHaveBeenCalledWith({ fixedContextSize: "max" });

    await act(async () => trigger.click());
    await act(async () => {
      const bucketOption = screen.getAllByRole("option").find((opt) => opt.textContent?.includes("32k"));
      bucketOption?.click();
    });
    expect(onUpdate).toHaveBeenCalledWith({ fixedContextSize: 32768 });

    await act(async () => trigger.click());
    await act(async () => {
      const autoOption = screen.getAllByRole("option").find((opt) => opt.textContent?.includes("Automatic"));
      autoOption?.click();
    });
    expect(onUpdate).toHaveBeenCalledWith({ fixedContextSize: null });
  });
});

describe("closing settings", () => {
  it("calls onClose when close button clicked or Escape pressed", async () => {
    const onClose = vi.fn();
    renderSettings("general", { onClose });

    const closeBtn = screen.getByRole("button", { name: "Close" });
    await act(async () => closeBtn.click());
    expect(onClose).toHaveBeenCalledTimes(1);

    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    });
    expect(onClose).toHaveBeenCalledTimes(2);
  });
});

