// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import BrowserBar from "../BrowserBar";
import AgentControlBar from "../browser/AgentControlBar";
import AgentFooter from "../browser/AgentFooter";
import { translations } from "../translations";
import type { BrowserAgentState } from "../types";

/** While the agent browses, the bar shows its page read-only and the control bar offers Pause, Take over and Stop. */

const t = (key: string) => translations.en[key] || key;

const agentApi = {
  stop: vi.fn(async () => ({ success: true })),
  pause: vi.fn(async () => ({ success: true })),
  resume: vi.fn(async () => ({ success: true })),
  takeOver: vi.fn(async () => ({ success: true })),
  sendInput: vi.fn(async () => ({ success: true })),
  onState: vi.fn(() => () => {}),
  onConsent: vi.fn(() => () => {}),
  answerConsent: vi.fn(async () => ({ success: true })),
};

const CLICKING: BrowserAgentState = {
  active: true,
  step: "clicking",
  mode: "active",
  targetRef: "@e12",
  targetLabel: "Filter labels",
  stepCount: 4,
  url: "https://github.com/Lucki74/draggy/issues",
  title: "Issues",
  handoff: null,
  isolated: true,
  visionCaptioner: false,
  previewDataUrl: null,
};

beforeEach(() => {
  for (const call of Object.values(agentApi)) call.mockClear();
  (window as unknown as { draggy: unknown }).draggy = {
    browserBar: {
      action: vi.fn(async () => ({ success: true })),
      setMenuOpen: vi.fn(async () => ({ success: true })),
      setAdblock: vi.fn(async () => ({ success: true })),
      onState: () => () => {},
    },
    browserAgent: agentApi,
  };
});

afterEach(cleanup);

describe("the bar over the agent's page", () => {
  it("shows the address read-only with its isolated profile", () => {
    render(<BrowserBar t={t} embedded agent={CLICKING} />);
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(screen.getByText("github.com")).toBeTruthy();
    expect(screen.getByText("/Lucki74/draggy/issues")).toBeTruthy();
    expect(screen.getByText(t("browserIsolated"))).toBeTruthy();
    expect(screen.queryByRole("button", { name: t("browserSendToChat") })).toBeNull();
  });

  it("keeps history to the agent until the user takes over", () => {
    const { rerender } = render(<BrowserBar t={t} embedded agent={CLICKING} />);
    const back = () => screen.getByRole("button", { name: t("browserBack") }) as HTMLButtonElement;
    expect(back().disabled).toBe(true);
    rerender(<BrowserBar t={t} embedded agent={{ ...CLICKING, mode: "takeover" }} />);
    expect(back().disabled).toBe(false);
    fireEvent.click(back());
    expect(agentApi.sendInput).toHaveBeenCalledWith({ kind: "history", action: "back" });
  });

  it("offers the user's own page to the chat in user mode", () => {
    render(<BrowserBar t={t} embedded />);
    expect(screen.getByRole("textbox", { name: t("browserAddress") })).toBeTruthy();
    expect(screen.getByRole("button", { name: t("browserSendToChat") })).toBeTruthy();
  });

  it("does not listen to the agent, in the pane or in the separate window", () => {
    render(<BrowserBar t={t} embedded />);
    render(<BrowserBar t={t} />);
    expect(agentApi.onState).not.toHaveBeenCalled();
    expect(agentApi.onConsent).not.toHaveBeenCalled();
  });
});

describe("the agent's control bar", () => {
  it("names the step, the ref and the element", () => {
    render(<AgentControlBar t={t} agent={CLICKING} />);
    const status = screen.getByRole("status").textContent ?? "";
    expect(status).toContain(t("browserAgentClicking"));
    expect(status).toContain("@e12");
    expect(status).toContain("Filter labels");
  });

  it("pauses, takes over and stops through main", () => {
    render(<AgentControlBar t={t} agent={CLICKING} />);
    fireEvent.click(screen.getByRole("button", { name: t("browserAgentPause") }));
    fireEvent.click(screen.getByRole("button", { name: t("browserAgentTakeOver") }));
    fireEvent.click(screen.getByRole("button", { name: t("browserAgentStop") }));
    expect(agentApi.pause).toHaveBeenCalledTimes(1);
    expect(agentApi.takeOver).toHaveBeenCalledTimes(1);
    expect(agentApi.stop).toHaveBeenCalledTimes(1);
  });

  it("offers Resume once paused, and drops Take over once the user is in control", () => {
    const { rerender } = render(<AgentControlBar t={t} agent={{ ...CLICKING, mode: "paused" }} />);
    expect(screen.getByRole("status").textContent).toBe(t("browserAgentPaused"));
    fireEvent.click(screen.getByRole("button", { name: t("browserAgentResume") }));
    expect(agentApi.resume).toHaveBeenCalledTimes(1);
    rerender(<AgentControlBar t={t} agent={{ ...CLICKING, mode: "takeover" }} />);
    expect(screen.getByRole("status").textContent).toBe(t("browserAgentInControl"));
    expect(screen.queryByRole("button", { name: t("browserAgentTakeOver") })).toBeNull();
  });

  it("asks for the user by host only when a sign-in needs them", () => {
    render(<AgentControlBar t={t} agent={{ ...CLICKING, mode: "needs_user", handoff: { kind: "login", host: "github.com" } }} />);
    const status = screen.getByRole("status").textContent ?? "";
    expect(status).toContain(t("browserNeedsYou"));
    expect(status).toContain(t("browserHandoffLogin").replace("{host}", "github.com"));
    fireEvent.click(screen.getByRole("button", { name: t("browserAgentTakeOver") }));
    fireEvent.click(screen.getByRole("button", { name: t("browserAgentResume") }));
    expect(agentApi.takeOver).toHaveBeenCalledTimes(1);
    expect(agentApi.resume).toHaveBeenCalledTimes(1);
  });
});

describe("the agent's footer", () => {
  it("counts steps, names the isolated profile and says the captioner is off", () => {
    render(<AgentFooter t={t} agent={CLICKING} />);
    expect(screen.getByText(`${t("browserAgentStep").replace("{count}", "4")} · ${t("browserIsolatedProfile")}`)).toBeTruthy();
    expect(screen.getByText(t("browserVisionOff"))).toBeTruthy();
  });

  it("leaves out the count before the first step and the profile where it is shared", () => {
    render(<AgentFooter t={t} agent={{ ...CLICKING, stepCount: 0, isolated: false }} />);
    expect(screen.queryByText(/Step/)).toBeNull();
    expect(screen.queryByText(t("browserIsolatedProfile"))).toBeNull();
  });
});
