// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";
import { noLimitsOf, setPendingNoLimits, takePendingNoLimits } from "../noLimits/chatFlag";
import { stageLabel } from "../noLimits/useNoLimits";
import { baseName, installedVariant, isUnrestricted, pickVariant, variantDistance, variantQueries } from "../noLimits/variants";
import { sameGeneration } from "../app/useChatGeneration";
import { translations } from "../translations";
import type { ChatSession, LibraryModel } from "../types";

afterEach(cleanup);

const MODEL = "Qwen3-8B-Q4_K_M.gguf";
const t = (key: string) => translations.en[key] ?? key;
const result = (repo: string, sizes: string[]): LibraryModel => ({ name: repo, repo, description: "", capabilities: [], sizes });

describe("unrestricted builds of a model", () => {
  it("tells them apart by the words in their name", () => {
    expect(isUnrestricted("Qwen3-8B-abliterated-Q4_K_M.gguf")).toBe(true);
    expect(isUnrestricted("mlabonne/gemma-3-12b-it-heretic")).toBe(true);
    expect(isUnrestricted(MODEL)).toBe(false);
  });

  it("looks them up by the base name, never by a single word", () => {
    expect(baseName(MODEL)).toBe("qwen3-8b");
    expect(baseName("Qwen3-8B-abliterated-GGUF")).toBe("qwen3-8b");
    expect(baseName("llama.gguf")).toBeNull();
    expect(variantQueries(MODEL)).toEqual(["Qwen3-8B heretic", "Qwen3-8B abliterated"]);
    expect(variantQueries("llama.gguf")).toEqual([]);
  });

  it("counts the words in front of the base name and refuses another model", () => {
    expect(variantDistance(MODEL, "huihui-ai/Qwen3-8B-abliterated")).toBe(0);
    expect(variantDistance(MODEL, "someone/Qwen3-8B-abliterated-v2-GGUF")).toBe(0);
    expect(variantDistance(MODEL, "someone/Josiefied-Qwen3-8B-abliterated")).toBe(1);
    expect(variantDistance(MODEL, "someone/Qwen3-8B-VL-abliterated")).toBeNull();
    expect(variantDistance(MODEL, "Qwen/Qwen3-8B-GGUF")).toBeNull();
  });

  it("prefers an installed build in the same quantization", () => {
    const installed = [MODEL, "Qwen3-8B-abliterated-Q8_0.gguf", "Qwen3-8B-abliterated-Q4_K_M.gguf", "other-heretic-Q4_K_M.gguf"];
    expect(installedVariant(MODEL, installed)).toBe("Qwen3-8B-abliterated-Q4_K_M.gguf");
    expect(installedVariant(MODEL, [MODEL])).toBeNull();
  });

  it("downloads the nearest repository in the model's own quantization", () => {
    const pick = pickVariant(MODEL, [
      result("a/Josiefied-Qwen3-8B-abliterated-GGUF", ["Q4_K_M"]),
      result("b/Qwen3-8B-abliterated-GGUF", ["Q8_0", "Q4_K_M"]),
      result("c/Qwen3-8B-GGUF", ["Q4_K_M"]),
    ]);
    expect(pick).toEqual({ repo: "b/Qwen3-8B-abliterated-GGUF", quant: "Q4_K_M", reference: "b/Qwen3-8B-abliterated-GGUF:Q4_K_M" });
    expect(pickVariant("Qwen3-8B-F16.gguf", [result("b/Qwen3-8B-heretic-GGUF", ["Q8_0"])])?.quant).toBe("Q8_0");
    expect(pickVariant(MODEL, [result("c/Qwen3-8B-GGUF", ["Q4_K_M"])])).toBeNull();
  });
});

describe("the No limits flag of a chat", () => {
  it("waits for a chat's first message, then its saved generation wins", () => {
    setPendingNoLimits("blank-1", { noLimits: true, limitedModel: MODEL });
    expect(noLimitsOf("blank-1", undefined)).toEqual({ noLimits: true, limitedModel: MODEL });

    const session = { id: "blank-1", generation: { model: "x", noLimits: false } } as ChatSession;
    expect(noLimitsOf("blank-1", session).noLimits).toBe(false);

    expect(takePendingNoLimits("blank-1")).toEqual({ noLimits: true, limitedModel: MODEL });
    expect(takePendingNoLimits("blank-1")).toEqual({});
    expect(noLimitsOf("blank-1", undefined)).toEqual({ noLimits: false });
  });

  it("is part of what a saved generation compares", () => {
    expect(sameGeneration({ model: "a" }, { model: "a", noLimits: false })).toBe(true);
    expect(sameGeneration({ model: "a" }, { model: "a", noLimits: true })).toBe(false);
    expect(sameGeneration({ model: "a", noLimits: true }, { model: "a", noLimits: true, limitedModel: "b" })).toBe(false);
  });

  it("names each build step and counts Heretic's trials", () => {
    expect(stageLabel({ stage: "convert" }, t)).toBe("Converting to GGUF");
    expect(stageLabel({ stage: "abliterate", done: 3, total: 200 }, t)).toBe("Removing refusals · Trial 3 of 200");
    expect(stageLabel({ stage: "abliterate" }, t)).toBe("Removing refusals");
  });
});

describe("No limits in the composer", () => {
  const openMenu = () => fireEvent.click(screen.getByRole("button", { name: "Add context" }));

  it("is an on/off item in the + menu", () => {
    const onNoLimits = vi.fn();
    render(<ComposerPreview onNoLimits={onNoLimits} />);
    openMenu();
    const item = screen.getByRole("menuitemcheckbox", { name: "No limits" });
    expect(item.getAttribute("aria-checked")).toBe("false");
    fireEvent.click(item);
    expect(onNoLimits).toHaveBeenCalledWith(true);
  });

  it("shows a chip while on that turns it off", () => {
    const onNoLimits = vi.fn();
    render(<ComposerPreview noLimits onNoLimits={onNoLimits} />);
    fireEvent.click(screen.getByTitle(/No limits is on in this chat/));
    expect(onNoLimits).toHaveBeenCalledWith(false);
  });

  it("is absent where the screen offers no switch", () => {
    render(<ComposerPreview noLimits />);
    openMenu();
    expect(screen.queryByRole("menuitemcheckbox", { name: "No limits" })).toBeNull();
    expect(screen.queryByTitle(/No limits is on in this chat/)).toBeNull();
  });
});
