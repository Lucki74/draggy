// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { translations } from "../translations";
import { GLYPHS } from "../ui/icons/glyphs.generated";

/** The Settings row for the agent's Chrome for Testing: what agreeing to it says, and what Remove leaves behind. */

const english = (key: string) => translations.en[key] || key;

const MISSING = {
  state: "missing",
  version: "131.0.6778.85",
  bytes: 160_000_000,
  diskBytes: 400_000_000,
  platform: "mac-arm64",
  sha256: "ab",
  folder: "/data/browser/chrome-for-testing",
};
const READY = { state: "ready", engine: "chrome-for-testing", version: "131.0.6778.85" };

let status: Record<string, unknown>;
let driver: Record<string, ReturnType<typeof vi.fn>>;

beforeEach(() => {
  vi.resetModules();
  status = MISSING;
  driver = {
    status: vi.fn(async () => status),
    install: vi.fn(async () => ({ success: true })),
    cancel: vi.fn(async () => ({ success: true })),
    remove: vi.fn(async () => {
      status = MISSING;
      return { success: true };
    }),
    onProgress: vi.fn(() => () => {}),
    onStatus: vi.fn(() => () => {}),
  };
  vi.stubGlobal("ResizeObserver", class {
    observe() {}
    disconnect() {}
  });
  (window as unknown as { draggy: unknown }).draggy = {
    browserDriver: driver,
    browserBar: { onState: () => () => {}, action: vi.fn(), setMenuOpen: vi.fn(), setAdblock: vi.fn() },
    browserPane: {
      setBounds: vi.fn(async () => ({ success: true })),
      setVisible: vi.fn(async () => ({ success: true })),
      onOpen: () => () => {},
      tabs: vi.fn(async () => ({ success: true, tabs: [] })),
      onTabs: () => () => {},
    },
    browserAgent: { onState: () => () => {} },
  };
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

async function renderRow(withPane = false) {
  const { AgentBrowserRow } = await import("../settings/ChatPages");
  const { default: BrowserPane } = await import("../browser/BrowserPane");
  render(
    <>
      <AgentBrowserRow t={english} />
      {withPane && <BrowserPane t={english} />}
    </>,
  );
  await act(async () => {});
}

describe("the agent browser row in Settings", () => {
  it("asks with the same facts as the Agent setup card, and downloads only on Download", async () => {
    await renderRow();
    fireEvent.click(screen.getByRole("button", { name: english("agentBrowserSetUp") }));
    const dialog = screen.getByRole("dialog");
    expect(dialog.textContent).toContain(english("browserSetupIntro"));
    expect(within(dialog).getAllByRole("listitem").map((item) => item.textContent)).toEqual([
      "SHA-256 verified · Official Google build 131.0.6778.85, pinned in Draggy. A 160 MB download that unpacks to about 400 MB",
      "Stored on this computer · /data/browser/chrome-for-testing. The agent's browser profile and cache go next to it and grow as it browses",
      "On demand (0 RAM once it quits) · Starts at the agent's first browser step. Quits when the agent closes it, when you close the Browser pane, about 5 minutes after its last browser step, when you remove it in Settings, or when Draggy quits",
      "Isolated profile · Separate from your personal Chrome, its cookies and its history",
      "Vision captioner off by default · The agent reads the page structure and accessibility tree first",
    ]);
    // Only the folder path may break inside a word, and only where it has no space to wrap at; measured in real engines.
    expect(within(dialog).getByText(MISSING.folder).className).toContain("wrap-anywhere");
    expect(dialog.querySelectorAll(".break-all, .wrap-anywhere")).toHaveLength(1);
    expect(driver.install).not.toHaveBeenCalled();
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: english("agentBrowserDownload") })));
    expect(driver.install).toHaveBeenCalledTimes(1);
  });

  it("where Chrome's sandbox cannot start, says why in the row and the Agent setup tab and offers no download", async () => {
    status = { state: "unavailable", reason: "sandbox", cause: "appArmor", installed: false };
    await renderRow(true);
    expect(screen.getByText(english("agentBrowserNoSandbox"))).toBeTruthy();
    expect(screen.queryByText(english("agentBrowserNoSandboxAppArmor"))).toBeNull();
    expect(screen.queryByRole("button", { name: english("agentBrowserSetUp") })).toBeNull();
    expect(screen.queryByRole("button", { name: english("remove") })).toBeNull();
    await act(async () => fireEvent.click(screen.getByRole("tab", { name: english("browserSetupTab") })));
    expect(screen.getByRole("heading", { name: english("agentBrowserNoSandboxTitle") })).toBeTruthy();
    expect(screen.getByText(english("agentBrowserNoSandboxAppArmor"))).toBeTruthy();
    expect(screen.getByText(english("agentBrowserNoSandboxDetail"))).toBeTruthy();
    expect(screen.queryByText(english("browserSetupTitle"))).toBeNull();
    expect(driver.install).not.toHaveBeenCalled();
  });

  it.each([false, true])("names the refusal in the address bar and the tab's icon, installed: %s", async (installed) => {
    status = { state: "unavailable", reason: "sandbox", cause: "appArmor", installed };
    await renderRow(true);
    const tab = screen.getByRole("tab", { name: english("browserSetupTab") });
    expect(tab.querySelector("path")?.getAttribute("d")).toBe(GLYPHS.warning.regular[0]);
    await act(async () => fireEvent.click(tab));
    expect(screen.getByLabelText(english("browserAddress")).textContent).toBe(english("agentBrowserNoSandboxTitle"));
    expect(screen.queryByText(english("browserSetupAddress"))).toBeNull();
  });

  it("lets the user remove a copy whose launch found no sandbox", async () => {
    status = { state: "unavailable", reason: "sandbox", cause: "other", installed: true };
    driver.remove = vi.fn(async () => {
      status = { ...status, installed: false };
      return { success: true };
    });
    await renderRow();
    fireEvent.click(screen.getByRole("button", { name: english("remove") }));
    await act(async () => fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: english("remove") })));
    expect(driver.remove).toHaveBeenCalledTimes(1);
    expect(screen.getByText(english("agentBrowserNoSandbox"))).toBeTruthy();
    expect(screen.queryByRole("button", { name: english("remove") })).toBeNull();
    expect(screen.queryByRole("button", { name: english("agentBrowserSetUp") })).toBeNull();
  });

  it("after Remove offers the setup again, in the row and as the pane's Agent setup tab", async () => {
    status = READY;
    await renderRow(true);
    expect(screen.queryByRole("tab", { name: english("browserSetupTab") })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: english("remove") }));
    await act(async () => fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: english("remove") })));
    expect(driver.remove).toHaveBeenCalledTimes(1);
    expect(screen.getByText(english("agentBrowserMissing").replace("{size}", "160"))).toBeTruthy();
    expect(screen.getByRole("button", { name: english("agentBrowserSetUp") })).toBeTruthy();
    expect(screen.getByRole("tab", { name: english("browserSetupTab") }).getAttribute("aria-selected")).toBe("false");
    expect(driver.install).not.toHaveBeenCalled();
  });
});
