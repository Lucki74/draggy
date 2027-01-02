// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import App from "../App";
import { SETTINGS_KEY } from "../storage";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

/** The first-run setup around its steps: what is said before it, and how fast clicks go through it. */

const en = (key: string) => translations.en[key];
const FILE = "/data/Draggy/draggy.db.corrupt-1";

function openSetup(notice: unknown = null, page = "/?onboarding=true") {
  installFakeDraggyApi();
  const api = window.draggy as unknown as Record<string, unknown>;
  api.db = { ...(api.db as object), openNotice: vi.fn(async () => notice) };
  window.history.pushState(null, "", page);
  render(<App />);
}

beforeEach(() => localStorage.setItem(SETTINGS_KEY, JSON.stringify({ language: "en" })));

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
  localStorage.clear();
  window.history.pushState(null, "", "/");
});

describe("a double click on Continue", () => {
  it("moves one step, not two", async () => {
    openSetup();
    await screen.findByRole("heading", { name: en("onbWelcomeTitle") });
    const button = () => screen.getByRole("button", { name: en("onbContinue") });

    fireEvent.click(button(), { detail: 1 });
    fireEvent.click(button(), { detail: 2 });

    expect(screen.getByRole("heading", { name: en("onbAppearanceTitle") })).toBeTruthy();
  });
});

describe("a damaged database that came back empty", () => {
  it("is explained before the setup, and once only", async () => {
    openSetup({ key: "chatsSetAsideLost", values: { file: FILE } });

    const dialog = await screen.findByRole("dialog", { name: en("chatsSetAsideTitle") });
    expect(dialog.textContent).toContain("Some messages could not be recovered.");
    expect(dialog.textContent).toContain(FILE);
    expect(screen.queryByRole("heading", { name: en("onbWelcomeTitle") })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: en("onbContinue") }));
    expect(await screen.findByRole("heading", { name: en("onbWelcomeTitle") })).toBeTruthy();

    await act(async () => fireEvent.click(screen.getByRole("button", { name: en("onbSkip") })));
    await waitFor(() => expect(document.querySelector("[data-region=composer]")).toBeTruthy());
    expect(screen.queryByText(new RegExp(FILE))).toBeNull();
  });
});

describe("the same notice in the app", () => {
  it("shows at the top, away from the send button", async () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ language: "en", modelName: "qwen3:8b" }));
    openSetup({ key: "chatsLocked", values: { file: FILE } }, "/");

    const notice = await screen.findByRole("alert");
    expect(notice.closest("[data-toast-host]")).toBeTruthy();
    expect(notice.closest("[data-region=composer]")).toBeNull();
  });
});

describe("the sandbox offer", () => {
  it("names the disk space the sandbox takes once unpacked, in every language", () => {
    for (const language of ["en", "fr", "es", "ru"]) expect(translations[language].onbExtraSandboxHint).toMatch(/5 (GB|Go|ГБ)/);
  });
});
