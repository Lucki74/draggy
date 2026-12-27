// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, renderHook, screen } from "@testing-library/react";
import { UpdatesGroup } from "../settings/UpdatesGroup";
import { updatesKind, whenText } from "../settings/updatesState";
import { useRecheckOnline } from "../app/useRecheckOnline";
import { translations } from "../translations";
import { defaultSettings, loadSettings } from "../app/settings";
import { SETTINGS_KEY } from "../storage";
import { putOff } from "../updates/offer";
import type { AppSettings, UpdaterState } from "../types";

const saves = vi.hoisted(() => ({ flush: vi.fn(async () => {}) }));
vi.mock("../storage", async (original) => ({
  ...(await original<typeof import("../storage")>()),
  flushSessionSaves: saves.flush,
}));

/** Updates in General: each state the main process can report and the versions of each part. */

const t = (key: string) => translations.en[key] ?? key;

const at = (daysAgo: number, hours: number, minutes: number) => {
  const when = new Date();
  when.setDate(when.getDate() - daysAgo);
  when.setHours(hours, minutes, 0, 0);
  return when.getTime();
};
const clock = (ms: number) => new Date(ms).toLocaleTimeString("en", { hour: "numeric", minute: "2-digit" });

let listeners: ((state: UpdaterState) => void)[] = [];
let settings: AppSettings;
const onUpdate = vi.fn((patch: Partial<AppSettings>) => {
  settings = { ...settings, ...patch };
});
let api: {
  state: UpdaterState;
  check: ReturnType<typeof vi.fn>;
  install: ReturnType<typeof vi.fn>;
  installEngine: ReturnType<typeof vi.fn>;
  engineBuild: string | null;
  image: { name: string; suite: string } | null;
};

function base(patch: Partial<UpdaterState>): UpdaterState {
  return { status: "current", version: null, percent: 0, notes: null, ...patch };
}

function setOnline(online: boolean) {
  Object.defineProperty(navigator, "onLine", { configurable: true, get: () => online });
}

beforeEach(() => {
  listeners = [];
  settings = defaultSettings;
  onUpdate.mockClear();
  setOnline(true);
  api = {
    state: base({}),
    check: vi.fn(async () => api.state),
    install: vi.fn(async () => api.state),
    installEngine: vi.fn(async () => api.state),
    engineBuild: "b11146",
    image: { name: "trixie-20261130", suite: "trixie" },
  };
  Object.assign(window, {
    draggy: {
      appInfo: async () => ({ version: "3.0.18", packaged: true }),
      gguf: { status: async () => ({ engineBuild: api.engineBuild, hasBinary: api.engineBuild !== null, runnerType: "vulkan" }) },
      sandbox: { image: async () => api.image },
      updater: {
        state: async () => api.state,
        check: api.check,
        install: api.install,
        installEngine: api.installEngine,
        onState: (callback: (state: UpdaterState) => void) => {
          listeners.push(callback);
          return () => {};
        },
      },
    },
  });
});

afterEach(() => {
  cleanup();
  putOff(null);
  delete (window as { draggy?: unknown }).draggy;
});

async function show(state: Partial<UpdaterState>) {
  api.state = base(state);
  render(<UpdatesGroup settings={settings} onUpdate={onUpdate} t={t} />);
  await screen.findByText("trixie-20261130");
}

const push = (state: Partial<UpdaterState>) => act(async () => listeners.forEach((listener) => listener(base(state))));

describe("the Updates section", () => {
  it("says Draggy is up to date and when it last checked", async () => {
    const checked = at(0, 14, 32);
    await show({ status: "current", checkedAt: checked });
    expect(screen.getByText("Draggy is up to date")).toBeTruthy();
    expect(screen.getByText(`Checked today at ${clock(checked)}.`)).toBeTruthy();
    const check = screen.getByRole("button", { name: "Check for updates" });
    await act(async () => check.click());
    expect(api.check).toHaveBeenCalledOnce();
  });

  it("has an Auto-update at startup switch, on by default and with no hint under it", async () => {
    await show({ status: "current" });
    const toggle = screen.getByRole("switch", { name: "Auto-update at startup" });
    expect(toggle.getAttribute("aria-checked")).toBe("true");
    expect(screen.getByText("Auto-update at startup").closest("[data-setting]")?.childElementCount).toBe(1);
    await act(async () => toggle.click());
    expect(onUpdate).toHaveBeenCalledWith({ autoUpdate: false });
  });

  it("has an Updates from main switch, off by default, that checks the main channel at once", async () => {
    await show({ status: "current" });
    expect(screen.getByText("Releases")).toBeTruthy();
    const toggle = screen.getByRole("switch", { name: "Updates from main" });
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    await act(async () => toggle.click());
    expect(onUpdate).toHaveBeenCalledWith({ mainUpdates: true });
    expect(api.check).toHaveBeenLastCalledWith({ main: true });
  });

  it("names the main channel once Updates from main is on", async () => {
    settings = { ...defaultSettings, mainUpdates: true };
    await show({ status: "current" });
    expect(screen.getByText("Main (dev builds)")).toBeTruthy();
    expect(screen.getByRole("switch", { name: "Updates from main" }).getAttribute("aria-checked")).toBe("true");
  });

  it("shows the switch off once turned off", async () => {
    settings = { ...defaultSettings, autoUpdate: false };
    await show({ status: "current" });
    expect(screen.getByRole("switch", { name: "Auto-update at startup" }).getAttribute("aria-checked")).toBe("false");
  });

  it("leaves the time out before the first answered check", async () => {
    await show({ status: "current" });
    expect(screen.queryByText(/Checked/)).toBeNull();
  });

  it("shows a check in progress with the last check and no second check", async () => {
    const checked = at(0, 8, 32);
    await show({ status: "checking", checkedAt: checked });
    expect(screen.getByText("Checking for updates…")).toBeTruthy();
    expect(screen.getByText(`Last checked today at ${clock(checked)}.`)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Check for updates" }).hasAttribute("disabled")).toBe(true);
  });

  it("asks once on opening when nothing was asked since launch, leaving the engine to its pace", async () => {
    await show({ status: "idle" });
    expect(api.check).toHaveBeenCalledExactlyOnceWith({ auto: true });
    expect(screen.getByText("Checking for updates…")).toBeTruthy();
  });

  it("offers a found build with its day, size, notes and both versions", async () => {
    const checked = at(0, 14, 32);
    await show({
      status: "available",
      version: "3.0.19",
      notes: "Updates\n\n- Zoom the window with Ctrl plus.",
      releasedAt: at(0, 9, 0),
      size: 190_000_000,
      checkedAt: checked,
    });
    expect(screen.getByText("Build 19 is available")).toBeTruthy();
    expect(screen.getByText(`Released today, 190 MB to download. Checked today at ${clock(checked)}.`)).toBeTruthy();
    expect(screen.getByText("What's new")).toBeTruthy();
    expect(screen.getByText("Zoom the window with Ctrl plus.")).toBeTruthy();
    expect(screen.getByText("v3.0.18")).toBeTruthy();
    expect(screen.getByText("v3.0.19")).toBeTruthy();
    expect(screen.getByText("build 18")).toBeTruthy();
    expect(screen.getByText("build 19")).toBeTruthy();

    await act(async () => screen.getByRole("button", { name: "Install and restart" }).click());
    expect(api.install).toHaveBeenCalledOnce();
  });

  it("saves the chats still waiting to be written before it installs and restarts", async () => {
    let saved = () => {};
    saves.flush.mockImplementationOnce(() => new Promise<void>((resolve) => (saved = resolve)));
    await show({ status: "available", version: "3.0.19", releasedAt: at(0, 9, 0) });

    await act(async () => screen.getByRole("button", { name: "Install and restart" }).click());
    expect(saves.flush).toHaveBeenCalledOnce();
    expect(api.install).not.toHaveBeenCalled();

    await act(async () => saved());
    expect(api.install).toHaveBeenCalledOnce();
  });

  it("leaves the size out when the feed has none", async () => {
    await show({ status: "available", version: "3.0.19", releasedAt: at(1, 9, 0) });
    expect(screen.getByText("Released yesterday.")).toBeTruthy();
  });

  it("folds the offer on Later and keeps the install", async () => {
    await show({ status: "available", version: "3.0.19", notes: "Faster start." });
    await act(async () => screen.getByRole("button", { name: "Later" }).click());
    expect(screen.queryByText("Faster start.")).toBeNull();
    expect(screen.queryByRole("button", { name: "Later" })).toBeNull();
    expect(screen.getByRole("button", { name: "Install and restart" })).toBeTruthy();
  });

  it("shows the download's progress without a second start", async () => {
    await show({ status: "downloading", version: "3.0.19", percent: 42 });
    expect(screen.getByText("Downloading… 42%")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Install and restart" }).hasAttribute("disabled")).toBe(true);
  });

  it("names a newer engine build with an Install button when auto-update is off", async () => {
    settings = { ...defaultSettings, autoUpdate: false };
    await show({ status: "current", engine: "b11203" });
    expect(screen.getByText("Local engine b11203 is available")).toBeTruthy();
    expect(screen.getByText("b11146")).toBeTruthy();
    expect(screen.getByText("b11203")).toBeTruthy();
    expect(screen.getByText("Local engine").closest("[data-setting]")?.lastElementChild?.textContent).toBe("llama.cpp, Vulkan build.");
    expect(screen.queryByRole("button", { name: "Restart now" })).toBeNull();
    await act(async () => screen.getByRole("button", { name: "Install" }).click());
    expect(api.installEngine).toHaveBeenCalledOnce();
  });

  it("keeps a newer engine build on the tab when its install failed, and says so", async () => {
    await show({ status: "current", engine: "b11203", engineFailed: true });
    expect(screen.getByText("Local engine b11203 is available")).toBeTruthy();
    expect(screen.getByText("The install failed. Something went wrong. Diagnostics has the details.")).toBeTruthy();
  });

  it("tells the user to stop the running model when engine install is busy", async () => {
    await show({ status: "current", engine: "b11203", engineBusy: true });
    expect(screen.getByText("Local engine b11203 is available")).toBeTruthy();
    expect(screen.getByText("Stop the running local model before installing this engine update.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Install" }).hasAttribute("disabled")).toBe(false);
  });

  it("names the reason a check failed and the last one that worked", async () => {
    const good = at(1, 22, 40);
    await show({ status: "error", failed: "check", reason: "timeout", checkedAt: good });
    expect(screen.getByText("The check failed")).toBeTruthy();
    expect(screen.getByText(`GitHub did not answer within 30 seconds. Last successful check yesterday at ${clock(good)}.`)).toBeTruthy();
    await act(async () => screen.getByRole("button", { name: "Try again" }).click());
    expect(api.check).toHaveBeenCalledOnce();
  });

  it("says which step failed and falls back to a general reason", async () => {
    await show({ status: "error", failed: "download", reason: "whatever" });
    expect(screen.getByText("The download failed")).toBeTruthy();
    expect(screen.getByText("Something went wrong. Diagnostics has the details.")).toBeTruthy();
  });

  it("says a download GitHub cut short or refused is about the update, not the update information", async () => {
    await show({ status: "error", failed: "download", reason: "server" });
    expect(screen.getByText("The download failed")).toBeTruthy();
    expect(screen.getByText("GitHub did not send the update. Try again later.")).toBeTruthy();
  });

  it("keeps checking enabled even when navigator.onLine is false", async () => {
    setOnline(false);
    const checked = at(1, 22, 40);
    await show({ status: "current", checkedAt: checked });
    expect(screen.getByText("Draggy is up to date")).toBeTruthy();
    expect(screen.queryByText("This computer is offline")).toBeNull();
    const button = screen.getByRole("button", { name: "Check for updates" });
    expect(button.hasAttribute("disabled")).toBe(false);
    await act(async () => button.click());
    expect(api.check).toHaveBeenCalledOnce();
  });

  it("asks on opening even when navigator.onLine is false", async () => {
    setOnline(false);
    await show({ status: "idle" });
    expect(api.check).toHaveBeenCalledOnce();
    expect(screen.getByText("Checking for updates…")).toBeTruthy();
    expect(screen.queryByText("This computer is offline")).toBeNull();
  });

  it("shows the actual network failure when a check fails while navigator.onLine is false", async () => {
    setOnline(false);
    const checked = at(1, 22, 40);
    await show({ status: "error", failed: "check", reason: "unreachable", checkedAt: checked });
    expect(screen.getByText("The check failed")).toBeTruthy();
    expect(
      screen.getByText(
        `Draggy could not reach GitHub. Check the internet connection, and any proxy or firewall. Last successful check yesterday at ${clock(checked)}.`,
      ),
    ).toBeTruthy();
    expect(screen.queryByText("This computer is offline")).toBeNull();
    const retry = screen.getByRole("button", { name: "Try again" });
    expect(retry.hasAttribute("disabled")).toBe(false);
    await act(async () => retry.click());
    expect(api.check).toHaveBeenCalledOnce();

    await push({ status: "current", checkedAt: checked });
    expect(screen.getByText("Draggy is up to date")).toBeTruthy();
  });

  it("reads each part's version from the app", async () => {
    await show({ status: "current" });
    expect(screen.getByText("v3.0.18 (build 18)")).toBeTruthy();
    expect(screen.getByText("build 18")).toBeTruthy();
    expect(screen.getByText("b11146")).toBeTruthy();
    expect(screen.getByText("trixie-20261130")).toBeTruthy();
    expect(screen.getByText("Releases")).toBeTruthy();
  });

  it("describes only the engine's build and the image's Debian release", async () => {
    await show({ status: "current" });
    expect(screen.getByText("Local engine").closest("[data-setting]")?.lastElementChild?.textContent).toBe("llama.cpp, Vulkan build.");
    expect(screen.getByText("Sandbox image").closest("[data-setting]")?.lastElementChild?.textContent).toBe("Debian 13");
    for (const label of ["Channel", "Auto-update at startup", "Draggy", "Core"]) {
      expect(screen.getByText(label).closest("[data-setting]")?.childElementCount, label).toBe(1);
    }
  });

  it("reads the engine's build again after a check installed a newer one", async () => {
    await show({ status: "current" });
    expect(screen.getByText("b11146")).toBeTruthy();
    api.engineBuild = "b12870";
    await push({ status: "current", engineInstalled: "b12870" });
    expect(await screen.findByText("b12870")).toBeTruthy();
  });

  it("leaves the sandbox out where it is not set up, and says when there is no engine", async () => {
    api.image = null;
    api.engineBuild = null;
    api.state = base({});
    render(<UpdatesGroup settings={settings} onUpdate={onUpdate} t={t} />);
    expect(await screen.findByText("Not installed")).toBeTruthy();
    expect(screen.queryByText("Sandbox image")).toBeNull();
    expect(screen.queryByText(/llama\.cpp/)).toBeNull();
  });
});

describe("the update state", () => {
  it("maps every updater status to its display kind", () => {
    const kind = (status: UpdaterState["status"]) => updatesKind(base({ status }));
    expect(kind("current")).toBe("current");
    expect(kind("idle")).toBe("checking");
    expect(kind("checking")).toBe("checking");
    expect(kind("available")).toBe("available");
    expect(kind("downloading")).toBe("available");
    expect(kind("installing")).toBe("available");
    expect(kind("error")).toBe("failed");
    expect(kind("disabled")).toBe("disabled");
  });

  it("writes older days as a date", () => {
    const now = new Date(2026, 11, 2, 12, 0);
    const older = new Date(2026, 10, 28, 9, 5).getTime();
    expect(whenText(older, t, now)).toBe(`on Nov 28 at ${clock(older)}`);
  });
});

describe("going back online", () => {
  it("checks again as a check the user did not ask for, leaving the engine to its pace", () => {
    renderHook(() => useRecheckOnline());
    window.dispatchEvent(new Event("online"));
    expect(api.check).toHaveBeenCalledWith({ auto: true });
  });
});

describe("the auto-update switch", () => {
  afterEach(() => localStorage.clear());

  it("keeps a stored off value, which the next launch's splash reads", () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ autoUpdate: false }));
    expect(loadSettings().autoUpdate).toBe(false);
  });
});
