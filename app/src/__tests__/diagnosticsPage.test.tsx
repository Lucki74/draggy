// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defaultSettings } from "../app/settings";
import SettingsPage from "../settings/SettingsPage";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

const t = (key: string) => translations.en[key] || key;
const onClose = vi.fn();
const AT = "2026-01-02T03:04:05.000Z";

beforeEach(() => {
  installFakeDraggyApi();
  const line = JSON.stringify({ ts: AT, level: "INFO", scope: "engine", msg: "started" });
  (window as unknown as { draggy: { readLogs: unknown } }).draggy.readLogs = vi.fn(async () => `${line}\n`);
});

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
  onClose.mockClear();
});

async function openLog() {
  await act(async () => {
    render(
      <SettingsPage
        settings={{ ...defaultSettings, modelName: "qwen3:8b" }}
        chatModel="qwen3:8b"
        request={{ tab: "diagnostics", id: 0 }}
        onUpdate={() => {}}
        onSelectChatModel={() => {}}
        projects={[]}
        activeProjectId=""
        onAddProject={async () => null}
        onRenameProject={() => {}}
        onRemoveProject={() => {}}
        onSetPermissionMode={() => {}}
        onRevokeGrant={() => {}}
        onClearChats={() => {}}
        onClearSessions={() => {}}
        onClose={onClose}
      />,
    );
  });
  await screen.findByText("started");
}

describe("the log in Settings", () => {
  it("leaves the full screen with the first Escape and Settings with the second", async () => {
    await openLog();
    fireEvent.click(screen.getByRole("button", { name: t("diagFullscreen") }));
    expect(screen.getByRole("dialog", { name: t("diagViewer") }).contains(document.activeElement)).toBe(true);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("shows the time on the wall clock", async () => {
    // Half past the hour in any zone, so the text in the file is never the right answer.
    const at = "2026-01-02T03:04:05+12:30";
    const line = JSON.stringify({ ts: at, level: "INFO", scope: "engine", msg: "started" });
    vi.mocked(window.draggy!.readLogs).mockResolvedValue(`${line}\n`);
    await openLog();
    const two = (part: number) => String(part).padStart(2, "0");
    const local = new Date(at);
    expect(screen.getByText(`${two(local.getHours())}:${two(local.getMinutes())}:${two(local.getSeconds())}`)).toBeTruthy();
  });
});
