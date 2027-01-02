// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";

/** The composer is the text over one row of controls. A narrow one folds part of the row into the add menu. */

afterEach(cleanup);

describe("the narrow composer", () => {
  it("keeps the tools and the model chip, and folds the context wheel and mic into the menu", () => {
    render(<ComposerPreview narrow language="fr" />);

    expect(screen.getByTestId("composer-tools")).toBeTruthy();
    expect(screen.getByRole("slider", { name: "Effort de réflexion" })).toBeTruthy();
    const row = screen.getByTestId("composer-row");
    expect(row.textContent).toContain("qwen3");
    expect(row.querySelector('[aria-label^="Fenêtre de contexte"]')).toBeNull();
    expect(screen.queryByRole("button", { name: "Dictée vocale" })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Ajouter du contexte" }));
    expect(screen.getByText("Fenêtre de contexte · 29%")).toBeTruthy();
    expect(screen.getByRole("menuitem", { name: "Dictée vocale" })).toBeTruthy();
  });

  it("goes from the text to the tools, the model and Send, in the order they stand", () => {
    render(<ComposerPreview attachedFiles={[]} />);

    const form = screen.getByRole("textbox").closest("form")!;
    const stops = [...form.querySelectorAll<HTMLElement>('textarea, button:not([tabindex="-1"]), [role="slider"]')].map((stop) => stop.getAttribute("aria-label") ?? stop.textContent);
    expect(stops).toEqual([
      "Message",
      "Add context",
      "Web access",
      expect.stringMatching(/^Permission/),
      "Thinking effort",
      expect.stringContaining("qwen3"),
      expect.stringMatching(/^Context window/),
      "Voice input",
      "Send",
    ]);
  });

  it("keeps every control in the row when there is room", () => {
    render(<ComposerPreview />);

    expect(screen.getByRole("button", { name: "Voice input" })).toBeTruthy();
    expect(screen.getByTestId("composer-row").querySelector('[aria-label^="Context window"]')).toBeTruthy();
  });
});
