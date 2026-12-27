// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";

vi.mock("../Logo", () => ({ default: () => <i data-testid="draggy-logo" /> }));

afterEach(cleanup);

describe("the model button in the composer", () => {
  it.each([
    ["qwen3-8b.gguf", "qwen3 8b", "qwen"],
    ["@relay/mistral-5-nano", "mistral-5-nano", "mistral"],
  ])("shows the model's own logo, whoever runs it: %s", (model, name, logo) => {
    render(<ComposerPreview model={model} />);
    expect(screen.getByRole("button", { name }).querySelector(`[data-icon="${logo}"]`)).not.toBeNull();
  });

  it("shows the Draggy mark for a model on Draggy's engine whose name gives no logo", () => {
    render(<ComposerPreview model="house-8b.gguf" />);
    expect(screen.getByRole("button", { name: "house 8b" }).querySelector("[data-testid=draggy-logo]")).not.toBeNull();
  });

  it("shows the cloud for such a model while its provider is unknown", () => {
    render(<ComposerPreview model="@gone/house-x" />);
    const button = screen.getByRole("button", { name: /house/i });
    expect(button.querySelector("[data-icon], [data-testid=draggy-logo]")).toBeNull();
    expect(button.querySelector("svg")).not.toBeNull();
  });
});
