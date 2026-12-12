// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { translations } from "../translations";

/** The Settings row for the agent's Chrome for Testing: what agreeing to it says, and what Remove leaves behind. */

const t = (key: string) => translations.en[key] || key;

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
      <AgentBrowserRow t={t} />
      {withPane && <BrowserPane t={t} />}
    </>,
  );
  await act(async () => {});
}

describe("the agent browser row in Settings", () => {
  it("asks with the same facts as the Agent setup card, and downloads only on Download", async () => {
    await renderRow();
    fireEvent.click(screen.getByRole("button", { name: t("agentBrowserSetUp") }));
    const dialog = screen.getByRole("dialog");
    expect(dialog.textContent).toContain(t("browserSetupIntro"));
    expect(within(dialog).getAllByRole("listitem").map((item) => item.textContent)).toEqual([
      "SHA-256 verified · Official Google build 131.0.6778.85, pinned in Draggy. A 160 MB download that unpacks to about 400 MB",
      "Stored on this computer · /data/browser/chrome-for-testing. The agent's browser profile and cache go next to it and grow as it browses",
      "On demand (0 RAM once it quits) · Starts at the agent's first browser step. Quits when the agent closes it, about 5 minutes after its last browser step, when you remove it in Settings, or when Draggy quits",
      "Isolated profile · Separate from your personal Chrome, its cookies and its history",
      "Vision captioner off by default · The agent reads the page structure and accessibility tree first",
    ]);
    expect(driver.install).not.toHaveBeenCalled();
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: t("agentBrowserDownload") })));
    expect(driver.install).toHaveBeenCalledTimes(1);
  });

  it("after Remove offers the setup again, in the row and as the pane's Agent setup tab", async () => {
    status = READY;
    await renderRow(true);
    expect(screen.queryByRole("tab", { name: t("browserSetupTab") })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: t("remove") }));
    await act(async () => fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: t("remove") })));
    expect(driver.remove).toHaveBeenCalledTimes(1);
    expect(screen.getByText(t("agentBrowserMissing").replace("{size}", "160"))).toBeTruthy();
    expect(screen.getByRole("button", { name: t("agentBrowserSetUp") })).toBeTruthy();
    expect(screen.getByRole("tab", { name: t("browserSetupTab") }).getAttribute("aria-selected")).toBe("false");
    expect(driver.install).not.toHaveBeenCalled();
  });
});
