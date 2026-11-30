// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";

vi.mock("../providers/modelOptions", () => ({
  useProviderGroups: () => [{ instanceId: "relay", label: "Relay", kind: "custom", type: "openai", models: [{ id: "m", ref: "relay/m", name: "M" }] }],
}));

afterEach(cleanup);

describe("the composer with a provider but no model picked", () => {
  it("asks for a pick and hides the load banner", () => {
    render(<ComposerPreview model="" />);
    expect((screen.getByRole("textbox") as HTMLTextAreaElement).placeholder).toBe("Pick a model to send messages");
    expect(screen.queryByRole("button", { name: "Open Models" })).toBeNull();
  });
});
