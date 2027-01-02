// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import BrowserConsentCards from "../chat/BrowserConsentCard";
import { useSiteQuestions } from "../app/useSiteQuestions";
import { translations } from "../translations";
import type { BrowserConsentAsk, BrowserConsentEvent } from "../types";

/** The agent asks above the message box, with three answers, whichever chat is on screen. */

const t = (key: string) => translations.en[key] || key;

let push: (event: BrowserConsentEvent) => void = () => {};
let cleanedUp = false;
const answerConsent = vi.fn(async () => ({ success: true }));
const TITLES: Record<string, string> = { trip: "Trip to Porto", bike: "A new bike" };

function Shell({ chatId = "trip", language = "en" }: { chatId?: string; language?: "en" | "fr" | "es" | "ru" }) {
  const { questions, settle } = useSiteQuestions();
  return <BrowserConsentCards questions={questions} chatId={chatId} titleOf={(id) => TITLES[id]} onSettled={settle} t={(key) => translations[language][key] || key} />;
}

const ask = (id: string, more: Partial<BrowserConsentAsk> = {}): BrowserConsentAsk => ({ id, host: `${id}.test`, reason: { kind: "form" }, chatId: "trip", ...more });
const card = (id: string) => screen.getAllByRole("alertdialog").find((one) => one.textContent?.includes(`${id}.test`))!;
const button = (id: string, name: string) => within(card(id)).getByRole<HTMLButtonElement>("button", { name: t(name) });

beforeEach(() => {
  answerConsent.mockClear();
  cleanedUp = false;
  (window as unknown as { draggy: unknown }).draggy = {
    browserAgent: {
      onConsent: (callback: typeof push) => {
        push = callback;
        return () => {
          cleanedUp = true;
        };
      },
      answerConsent,
    },
  };
});

afterEach(cleanup);

describe("one question", () => {
  it("shows nothing until the agent asks", () => {
    render(<Shell />);
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("names the site and offers once first, then no, and the session last", () => {
    render(<Shell />);
    act(() => push(ask("shop")));
    expect(card("shop")).toBeTruthy();
    const offered = within(card("shop")).getAllByRole("button").map((one) => one.textContent);
    expect(offered).toEqual(["allowOnce", "approvalNo", "browserConsentSession"].map(t));
    expect(screen.queryByText(/always/i)).toBeNull();
  });

  it("sends the choice and closes", async () => {
    render(<Shell />);
    act(() => push(ask("shop")));
    await act(async () => {
      fireEvent.click(button("shop", "browserConsentSession"));
    });
    expect(answerConsent).toHaveBeenCalledWith("shop", "session");
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it.each(["en", "fr", "es", "ru"] as const)("says why it asks in %s, from the kind and the button's name", (language) => {
    render(<Shell language={language} />);
    const kinds = ["form", "enter", "frame", "unnamed", "space"] as const;
    act(() => {
      push(ask("shop", { reason: { kind: "risky", name: "Buy $& ticket" } }));
      for (const kind of kinds) push(ask(kind, { reason: { kind } }));
    });
    const said = screen.getAllByRole("alertdialog").map((one) => one.querySelector("p:last-of-type")!.textContent!);
    expect(said).toHaveLength(6);
    expect(said[0]).toContain("Buy $& ticket");
    expect(new Set(said).size).toBe(6);
    for (const sentence of said) {
      expect(sentence).toMatch(/^\p{Lu}/u);
      expect(sentence).not.toMatch(/browserReason|\{name\}/);
    }
  });

  it("takes the focus without a button, and no press until it has been there for a moment", () => {
    vi.useFakeTimers();
    try {
      render(<Shell />);
      act(() => push(ask("shop")));
      expect(document.activeElement).toBe(card("shop"));
      const held = () => card("shop").querySelector("button")!.closest("[inert]") !== null;
      expect(held()).toBe(true);
      act(() => void vi.advanceTimersByTime(400));
      fireEvent.keyDown(window, { key: "a" });
      act(() => void vi.advanceTimersByTime(400));
      expect(held()).toBe(true);
      act(() => void vi.advanceTimersByTime(100));
      expect(held()).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("sends deny", async () => {
    render(<Shell />);
    act(() => push(ask("shop")));
    await act(async () => {
      fireEvent.click(button("shop", "approvalNo"));
    });
    expect(answerConsent).toHaveBeenCalledWith("shop", "deny");
  });

  it("disables the buttons while the answer is on its way", () => {
    answerConsent.mockImplementationOnce(() => new Promise(() => {}));
    render(<Shell />);
    act(() => push(ask("shop")));
    fireEvent.click(button("shop", "allowOnce"));
    expect(button("shop", "browserConsentSession").disabled).toBe(true);
  });

  it("clears when main withdraws the question", () => {
    render(<Shell />);
    act(() => push(ask("shop")));
    act(() => push({ id: "shop", settled: true }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("stops listening when it unmounts", () => {
    const { unmount } = render(<Shell />);
    unmount();
    expect(cleanedUp).toBe(true);
  });
});

describe("two chats that ask at once", () => {
  it("keeps the first question when the second comes", () => {
    render(<Shell />);
    act(() => push(ask("shop")));
    act(() => push(ask("bank", { chatId: "bike" })));
    expect(screen.getAllByRole("alertdialog")).toHaveLength(2);
  });

  it("answers one and leaves the other open, also when main says the first is settled", async () => {
    render(<Shell />);
    act(() => push(ask("shop")));
    act(() => push(ask("bank", { chatId: "bike" })));
    await act(async () => {
      fireEvent.click(button("bank", "allowOnce"));
    });
    act(() => push({ id: "bank", settled: true }));
    expect(answerConsent.mock.calls).toEqual([["bank", "once"]]);
    expect(screen.getAllByRole("alertdialog")).toHaveLength(1);
    expect(button("shop", "allowOnce").disabled).toBe(false);
  });

  it("leaves the focus on the permission card", () => {
    render(
      <>
        <div tabIndex={-1} data-testid="permission" />
        <Shell />
      </>,
    );
    screen.getByTestId("permission").focus();
    act(() => push(ask("shop")));
    expect(document.activeElement).toBe(screen.getByTestId("permission"));
  });

  it("says which chat asks only when another one is on screen", () => {
    const { rerender } = render(<Shell chatId="trip" />);
    act(() => push(ask("shop")));
    act(() => push(ask("bank", { chatId: "bike" })));
    act(() => push(ask("mail", { chatId: "gone" })));
    expect(card("shop").textContent).not.toContain("Trip to Porto");
    expect(card("bank").textContent).toContain("A new bike");
    expect(card("mail").textContent).toContain(t("browserConsentFromOther"));
    rerender(<Shell chatId="bike" />);
    expect(card("shop").textContent).toContain("Trip to Porto");
    expect(card("bank").textContent).not.toContain("A new bike");
  });

  it("does not let an answer meant for one question reach the next", async () => {
    render(<Shell />);
    act(() => push(ask("shop")));
    act(() => push(ask("bank", { chatId: "bike" })));
    expect(document.activeElement).toBe(card("shop"));
    // The second click of a double click, on the card that moved into the place of the answered one.
    fireEvent.click(button("bank", "allowOnce"), { detail: 2 });
    expect(answerConsent).not.toHaveBeenCalled();
  });
});
