// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";

vi.mock("../Logo", () => ({ default: () => <i data-testid="draggy-logo" /> }));

afterEach(cleanup);

describe("the model button in the composer", () => {
  it("shows the Draggy mark for a model on Draggy's engine", () => {
    render(<ComposerPreview model="qwen3-8b.gguf" />);
    expect(screen.getByRole("button", { name: "qwen3 8b" }).querySelector("[data-testid=draggy-logo]")).not.toBeNull();
  });

  it("shows the cloud for a provider's model", () => {
    render(<ComposerPreview model="@gone/gpt-x" />);
    const button = screen.getByRole("button", { name: /gpt/i });
    expect(button.querySelector("[data-testid=draggy-logo]")).toBeNull();
    expect(button.querySelector("svg")).not.toBeNull();
  });
});
