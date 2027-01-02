// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen, within } from "@testing-library/react";
import SettingsPage from "../settings/SettingsPage";
import { Group } from "../settings/Controls";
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
      {...handlers}
      {...overrides}
    />,
  );

  return handlers;
}

let fake: ReturnType<typeof installFakeDraggyApi>;

beforeEach(() => {
  fake = installFakeDraggyApi();
});

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
});

describe("the settings layout", () => {
  it.each<SettingsTab>(["appearance", "models", "code", "permissions"])("lets %s fill the window without cards", (tab) => {
    renderSettings(tab);

    const sections = [...document.querySelectorAll("section[data-setting]")];
    expect(sections.length).toBeGreaterThan(0);

    for (const section of sections) {
      const list = section.querySelector(":scope > .divide-y");
      if (list) expect(list.className).not.toContain("bg-surface-base");
      for (let node = section.parentElement; node && node !== document.body; node = node.parentElement) {
        expect(node.className).not.toMatch(/(^| )max-w-/);
      }
    }
  });

  it("keeps the card where a group asks for one, as setup does", () => {
    render(<Group title="Look" boxed>row</Group>);
    expect(screen.getByText("row").className).toContain("bg-surface-base");
  });
});

describe("the settings menu", () => {
  it("groups its pages by what they are about", () => {
    renderSettings("general");

    const menu = screen.getByRole("navigation", { name: "Settings" });
    const groups = [...menu.querySelectorAll(":scope > div")].map((group) => ({
      title: group.querySelector("p")?.textContent,
      pages: [...group.querySelectorAll("button")].map((button) => button.textContent),
    }));

    expect(groups).toEqual([
      { title: "App", pages: ["General", "Appearance", "Usage and costs", "Data", "Remote access", "Diagnostics"] },
      { title: "AI models", pages: ["Providers", "Models", "API"] },
      { title: "Chat and Code", pages: ["Chat", "Code", "Talk", "Projects", "Routines", "Hooks"] },
      { title: "Knowledge and tools", pages: ["Web", "Documents", "Memory", "Extensions"] },
      { title: "Safety", pages: ["Permissions", "Sandbox"] },
    ]);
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
        onClearChats={() => {}}
        onClearSessions={() => {}}
      />,
    );

    expect(await screen.findByRole("heading", { name: "Diagnostics" })).toBeTruthy();
  });

  it("ends General with Updates, which has no page of its own", async () => {
    renderSettings("general");

    const menu = screen.getByRole("navigation", { name: "Settings" });
    const allButtons = [...menu.querySelectorAll("button")].map((b) => b.textContent);
    expect(allButtons).not.toContain("Updates");

    const sections = [...document.querySelectorAll("main h3")].map((heading) => heading.textContent);
    expect(sections.slice(-2)).toEqual(["Updates", "Versions"]);
    expect((await screen.findAllByText("v1.2.4")).length).toBeGreaterThan(0);
  });
});

it("says that running the setup again wipes nothing", async () => {
  renderSettings("general");

  await screen.findByText("Go through the first-run setup again.");
  expect(screen.getByText("(Does not wipe your Draggy data)")).toBeTruthy();
});

describe("the command line tool row", () => {
  const mac = { state: "free", link: "/usr/local/bin/draggy", onPath: true };
  const installHint = "Adds a draggy command line interface (CLI) for using Draggy from a code editor such as Zed.";
  const installedHint =
    "Installed at /usr/local/bin/draggy. Point your code editor at draggy acp. Run draggy acp --setup in a terminal to choose a model.";

  it("is not there where the installer puts draggy on PATH", async () => {
    renderSettings("general");

    await screen.findByText("Run setup again");
    expect(screen.queryByText("Command line tool")).toBeNull();
  });

  it("explains what install adds, then shows next steps once linked, and returns on remove", async () => {
    fake.cliLink = mac;
    renderSettings("general");

    const install = await screen.findByRole("button", { name: "Install" });
    expect(screen.getByText(installHint)).toBeTruthy();
    expect(screen.queryByText(installedHint)).toBeNull();

    await act(async () => install.click());
    expect(fake.cliCalls).toEqual(["install"]);
    const remove = await screen.findByRole("button", { name: "Remove" });
    expect(screen.getByText(installedHint)).toBeTruthy();
    expect(screen.queryByText(installHint)).toBeNull();

    await act(async () => remove.click());
    expect(fake.cliCalls).toEqual(["install", "remove"]);
    await screen.findByRole("button", { name: "Install" });
    expect(screen.getByText(installHint)).toBeTruthy();
    expect(screen.queryByText(installedHint)).toBeNull();
  });

  it("shows the command to run by hand when the password prompt is closed", async () => {
    fake.cliLink = mac;
    fake.cliChange = { success: false, command: "sudo ln -sf '/Applications/Draggy.app/Contents/MacOS/draggy' /usr/local/bin/draggy" };
    renderSettings("general");

    const install = await screen.findByRole("button", { name: "Install" });
    await act(async () => install.click());
    expect(await screen.findByText("Run this in a terminal instead:")).toBeTruthy();
    expect(screen.getByText(fake.cliChange.command!)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Copy" })).toBeTruthy();
    expect(screen.queryByText(installHint)).toBeNull();
  });

  it("leaves another program's draggy alone and says where it is", async () => {
    fake.cliLink = { ...mac, state: "taken" };
    renderSettings("general");

    const install = await screen.findByRole("button", { name: "Install" });
    expect((install as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText("Another program is already at /usr/local/bin/draggy, so Draggy leaves it alone.")).toBeTruthy();
    expect(screen.queryByText(installHint)).toBeNull();
  });

  it("asks to move Draggy to Applications before linking", async () => {
    fake.cliLink = { ...mac, state: "moveApp" };
    renderSettings("general");

    const install = await screen.findByRole("button", { name: "Install" });
    expect((install as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText("Move Draggy to the Applications folder first.")).toBeTruthy();
    expect(screen.queryByText(installHint)).toBeNull();
  });

  it("says when the AppImage's link folder is not on PATH", async () => {
    fake.cliLink = { state: "linked", link: "/home/ann/.local/bin/draggy", onPath: false };
    renderSettings("general");

    expect(await screen.findByText("/home/ann/.local/bin is not on your PATH.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Remove" })).toBeTruthy();
    expect(screen.queryByText(/Installed at/)).toBeNull();
  });
});

describe("the browser rows", () => {
  it("defaults browser actions to on, without an off-by-default hint", async () => {
    const { onUpdate } = renderSettings("web");

    const toggle = screen.getByRole("switch", { name: "Browser actions" });
    expect(toggle.getAttribute("aria-checked")).toBe("true");

    const description = screen.getByText(/hover, drag, scroll/i);
    expect(description.textContent).not.toMatch(/off by default/i);
    expect(description.textContent).not.toMatch(/on by default/i);

    await act(async () => toggle.click());
    expect(onUpdate).toHaveBeenCalledWith({ browserActions: false });
  });
});

describe("the agent browser row", () => {
  const missing = { state: "missing", version: "131.0.6778.85", bytes: 160_000_000, platform: "mac-arm64", sha256: "ab" };

  /** Chrome for Testing's bridge answering `status`, with install and remove recorded. */
  function driver(status: Record<string, unknown>) {
    const browserDriver = {
      status: vi.fn(async () => status),
      install: vi.fn(async () => ({ success: true })),
      cancel: vi.fn(async () => ({ success: true })),
      remove: vi.fn(async () => ({ success: true })),
      onProgress: () => () => {},
      onStatus: () => () => {},
    };
    Object.assign(window.draggy!, { browserDriver });
    return browserDriver;
  }

  it("is not there on Windows, where the tools drive WebView2", async () => {
    renderSettings("web");

    await screen.findByRole("switch", { name: "Browser actions" });
    await act(async () => {});
    expect(screen.queryByText("Agent browser")).toBeNull();
  });

  it("downloads Chrome for Testing only after the user agrees", async () => {
    const browserDriver = driver(missing);
    renderSettings("web");

    const setUp = await screen.findByRole("button", { name: "Set up" });
    await act(async () => setUp.click());
    const dialog = screen.getByRole("dialog");
    expect(dialog.textContent).toContain("160 MB");
    expect(dialog.textContent).toContain("checks that the file hasn't been altered");
    expect(browserDriver.install).not.toHaveBeenCalled();

    await act(async () => within(dialog).getByRole("button", { name: "Download" }).click());
    expect(browserDriver.install).toHaveBeenCalledTimes(1);
  });

  it.each([
    [{ state: "unavailable", reason: "sandbox", cause: "appArmor", installed: true }, "The agent browser is not available on this system because Chrome's sandbox cannot start."],
    [{ state: "unavailable", reason: "arch" }, "The agent browser is not available on this computer."],
  ])("leaves out Browser actions where the agent browser cannot run: %o", async (status, reason) => {
    driver(status);
    renderSettings("web");

    expect(await screen.findByText(reason)).toBeTruthy();
    expect(screen.queryByRole("switch", { name: "Browser actions" })).toBeNull();
  });

  it("keeps Browser actions while the agent browser is only not set up", async () => {
    driver(missing);
    renderSettings("web");

    await screen.findByRole("button", { name: "Set up" });
    expect(screen.getByRole("switch", { name: "Browser actions" })).toBeTruthy();
  });

  it("removes a ready Chrome for Testing once confirmed", async () => {
    const browserDriver = driver({ state: "ready", engine: "chrome-for-testing", version: "131.0.6778.85" });
    renderSettings("web");

    expect(await screen.findByText("Chrome for Testing 131.0.6778.85")).toBeTruthy();
    await act(async () => screen.getByRole("button", { name: "Remove" }).click());
    expect(browserDriver.remove).not.toHaveBeenCalled();

    await act(async () => within(screen.getByRole("dialog")).getByRole("button", { name: "Remove" }).click());
    expect(browserDriver.remove).toHaveBeenCalledTimes(1);
  });
});

describe("Code's preferences", () => {
  it("writes thinking to Code's own field", async () => {
    const { onUpdate } = renderSettings("code");

    const thinking = screen.getByRole("radiogroup", { name: "Thinking effort" });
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
    expect(screen.queryByRole("heading", { name: "Indexed folders" })).toBeNull();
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

    const trigger = screen.getByRole("combobox", { name: "Context window" });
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

