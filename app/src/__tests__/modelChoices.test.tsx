// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import ModelChoices from "../providers/ModelChoices";
import { toggleFavoriteModel } from "../providers/favoriteModels";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";
import { useProviderOf, useProviders } from "../providers/useProviders";
import { translations } from "../translations";
import type { ProviderInstance, ProviderModel } from "../types";

const en = (key: string) => translations.en[key];

vi.mock("../Logo", () => ({ default: () => <i data-testid="draggy-logo" /> }));

const instance = (id: string, over: Partial<ProviderInstance> = {}): ProviderInstance => ({
  id, type: id, label: `Label ${id}`, name: id, kind: "cloud", protocol: "openai", baseUrl: "https://x/v1", enabled: true,
  pinnedModels: [], promptProfile: "auto", modelOverrides: {}, hasKey: true, keyHint: "1234", needsKey: true, newModels: [], ...over,
});

function stub(ggufs: string[], instances: ProviderInstance[]) {
  let kept = instances;
  const providers = {
    list: vi.fn(async () => kept),
    models: vi.fn(async () => ({ success: true, models: [] as ProviderModel[] })),
    update: vi.fn(async (id: string, patch: Partial<ProviderInstance>) => {
      kept = kept.map((item) => (item.id === id ? { ...item, ...patch } : item));
      return { success: true };
    }),
    catalog: vi.fn(async () => []),
    scan: vi.fn(async () => ({ success: true, servers: [] })),
  };
  const gguf = { listModels: vi.fn(async () => ggufs.map((filename) => ({ filename, size: 1 }))) };
  (window as unknown as { draggy: unknown }).draggy = { providers, gguf };
  return providers;
}

afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

const menu = (onPick = vi.fn()) => render(<ModelChoices open model="a.gguf" onPick={onPick} t={en} />);

describe("the composer's model list", () => {
  it("stays the flat list it was while no provider is on", async () => {
    stub(["a.gguf", "b.gguf"], [instance("off", { enabled: false, pinnedModels: ["x"] })]);
    menu();
    await screen.findByText("b");
    expect(screen.queryByText(en("draggyEngine"))).toBeNull();
    expect(screen.queryByText("x")).toBeNull();
  });

  it("puts each provider's ticked models under its name and logo, and picks the full reference", async () => {
    stub(["a.gguf"], [instance("openai", { pinnedModels: ["gpt-x"] })]);
    const onPick = vi.fn();
    menu(onPick);
    const group = await screen.findByRole("group", { name: "Label openai" });
    expect(group.querySelector('[data-icon="openai"]')).not.toBeNull();
    expect(screen.getByRole("group", { name: en("draggyEngine") }).textContent).toContain("a");
    fireEvent.click(group.querySelector("button")!);
    expect(onPick).toHaveBeenCalledWith("@openai/gpt-x", true);
  });

  it("leads every row with the model's own logo, or its provider's when the name gives none", async () => {
    stub(["Qwen4-35B-A3B-UD-IQ2_M.gguf", "house.gguf"], [instance("relay", { type: "openrouter", pinnedModels: ["mistral-5-nano", "x-ai/fast-1", "house-blend"] })]);
    render(<Starred initial={["@relay/mistral-5-nano", "@relay/house-blend", "Qwen4-35B-A3B-UD-IQ2_M.gguf"]} />);
    const relay = await screen.findByRole("group", { name: "Label relay" });
    const leads = (container: HTMLElement) =>
      [...container.querySelectorAll("[data-model-choice]")].map((button) => (button.firstElementChild as HTMLElement).dataset.icon ?? button.firstElementChild?.getAttribute("data-testid"));
    expect(leads(relay)).toEqual(["mistral", "xai", "openrouter"]);
    expect(leads(screen.getByRole("group", { name: en("draggyEngine") }))).toEqual(["qwen", "draggy-logo"]);

    // A favorite also says where it runs, once.
    const favorites = await screen.findByRole("group", { name: en("favoriteModels") });
    expect(leads(favorites)).toEqual(["mistral", "openrouter", "qwen"]);
    expect(pick(favorites, "@relay/mistral-5-nano").querySelectorAll('[data-icon="openrouter"]')).toHaveLength(1);
    expect(pick(favorites, "@relay/house-blend").querySelectorAll("[data-icon]")).toHaveLength(1);
    expect(pick(relay, "@relay/mistral-5-nano").querySelectorAll("[data-icon]")).toHaveLength(1);
  });

  it("offers a search past eight models, across every group", async () => {
    stub(["a.gguf", "b.gguf"], [instance("openai", { pinnedModels: ["m1", "m2", "m3", "m4", "m5", "m6", "zeta"] })]);
    menu();
    const search = await screen.findByLabelText(en("searchModelsPlaceholder"));
    fireEvent.change(search, { target: { value: "zet" } });
    expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual(["zeta"]);
  });

  it("shows a model by the name its provider gives, and the last list at once while the next is slow", async () => {
    const providers = stub([], [instance("claude", { kind: "account", pinnedModels: ["opus"] })]);
    providers.models.mockResolvedValue({ success: true, models: [{ id: "opus", name: "Opus 5.5", ref: "@claude/opus", contextLength: 1000000, maxOutputTokens: null, capabilities: ["completion"], cloud: true, pinned: true, noise: false, override: null }] });
    menu();
    await screen.findByText("Opus 5.5");
    cleanup();

    providers.models.mockReturnValue(new Promise(() => undefined));
    menu();
    expect(screen.getByText("Opus 5.5")).toBeTruthy();
  });

  it("lists again when a provider changes", async () => {
    stub(["a.gguf"], [instance("openai", { pinnedModels: [] })]);
    menu();
    await screen.findByText("a");
    const { result } = renderHook(() => useProviders({ scanOnOpen: false }));
    await act(async () => {
      await result.current.update("openai", { pinnedModels: ["late"] });
    });
    await screen.findByText("late");
  });
});

describe("the pill's provider", () => {
  it("is none for the engine, and follows a provider's changes", async () => {
    stub([], [instance("lm", { kind: "local", label: "LM" })]);
    expect(renderHook(() => useProviderOf("a.gguf")).result.current).toBeNull();
    const { result } = renderHook(() => useProviderOf("@lm/qwen"));
    await waitFor(() => expect(result.current?.label).toBe("LM"));
    const providers = renderHook(() => useProviders({ scanOnOpen: false })).result;
    await act(async () => {
      await providers.current.update("lm", { label: "Renamed" });
    });
    await waitFor(() => expect(result.current?.label).toBe("Renamed"));
  });
});

/** The menu with a favorites list kept the way the composer keeps it in the settings. */
function Starred({ initial, onPick = vi.fn() }: { initial: string[]; onPick?: (name: string, cloud: boolean) => void }) {
  const [favorites, setFavorites] = useState(initial);
  return (
    <ModelChoices
      open
      model="a.gguf"
      onPick={onPick}
      favorites={favorites}
      onToggleFavorite={(name) => setFavorites((current) => toggleFavoriteModel(current, name))}
      t={en}
    />
  );
}

const favoritesGroup = () => screen.queryByRole("group", { name: en("favoriteModels") });
const rowNames = (container: HTMLElement) =>
  [...container.querySelectorAll("[data-model-choice]")].map((button) => button.getAttribute("data-model-choice"));
const star = (container: HTMLElement, name: string) => container.querySelector<HTMLButtonElement>(`[data-favorite-toggle="${name}"]`)!;
const pick = (container: HTMLElement, name: string) => container.querySelector<HTMLButtonElement>(`[data-model-choice="${name}"]`)!;

describe("favorite models", () => {
  it("adds no Favorites section and no rows while nothing is starred", async () => {
    stub(["a.gguf", "b.gguf"], [instance("openai", { pinnedModels: ["gpt-x"] })]);
    render(<Starred initial={[]} />);
    await screen.findByText("gpt-x");
    expect(favoritesGroup()).toBeNull();
    expect(rowNames(document.body)).toEqual(["a.gguf", "b.gguf", "@openai/gpt-x"]);
  });

  it("stars a model without picking it, from a button beside the row rather than inside it", async () => {
    stub(["a.gguf", "b.gguf"], []);
    const onPick = vi.fn();
    render(<Starred initial={[]} onPick={onPick} />);
    await screen.findByText("b");
    const toggle = star(document.body, "b.gguf");
    expect(toggle.getAttribute("aria-pressed")).toBe("false");
    expect(toggle.getAttribute("aria-label")).toBe(en("addFavoriteModel"));
    expect(document.querySelectorAll("button button")).toHaveLength(0);

    fireEvent.click(toggle);
    expect(onPick).not.toHaveBeenCalled();
    const starred = star(screen.getByRole("group", { name: en("draggyEngine") }), "b.gguf");
    expect(starred.getAttribute("aria-pressed")).toBe("true");
    expect(starred.getAttribute("aria-label")).toBe(en("removeFavoriteModel"));
  });

  it("shows a starred model's star at all times and the others' only on hover or focus", async () => {
    stub(["a.gguf", "b.gguf"], []);
    render(<Starred initial={["a.gguf"]} />);
    await screen.findByText("b");
    const local = screen.getByRole("group", { name: en("draggyEngine") });
    expect(star(local, "a.gguf").className).toContain("opacity-100");
    expect(star(local, "a.gguf").className).toContain("text-warn");
    expect(star(local, "b.gguf").className).toContain("opacity-0");
    expect(star(local, "b.gguf").className).toContain("group-hover:opacity-100");
    expect(star(local, "b.gguf").className).toContain("focus-visible:opacity-100");
  });

  it("lists favorites first in the order they were starred, with their source, and keeps them in their own section", async () => {
    stub(["a.gguf", "b.gguf"], [instance("openai", { pinnedModels: ["gpt-x", "gpt-y"] })]);
    const onPick = vi.fn();
    render(<Starred initial={["@openai/gpt-y", "b.gguf"]} onPick={onPick} />);
    const favorites = await screen.findByRole("group", { name: en("favoriteModels") });
    await waitFor(() => expect(rowNames(favorites)).toEqual(["@openai/gpt-y", "b.gguf"]));
    expect(pick(favorites, "@openai/gpt-y").querySelector('[data-icon="openai"]')).not.toBeNull();
    expect(pick(favorites, "@openai/gpt-y").textContent).toContain("Label openai");
    expect(pick(favorites, "b.gguf").querySelector("[data-testid=draggy-logo]")).not.toBeNull();
    expect(rowNames(document.body)[0]).toBe("@openai/gpt-y");

    const openai = screen.getByRole("group", { name: "Label openai" });
    expect(rowNames(openai)).toEqual(["@openai/gpt-x", "@openai/gpt-y"]);
    expect(star(openai, "@openai/gpt-y").getAttribute("aria-pressed")).toBe("true");

    fireEvent.click(pick(favorites, "@openai/gpt-y"));
    expect(onPick).toHaveBeenCalledWith("@openai/gpt-y", true);
  });

  it("names the engine's section once a favorite sits above it, even with no provider on", async () => {
    stub(["a.gguf", "b.gguf"], []);
    render(<Starred initial={["b.gguf"]} />);
    await screen.findByRole("group", { name: en("favoriteModels") });
    expect(screen.getByRole("group", { name: en("draggyEngine") })).toBeTruthy();
  });

  it("skips a favorite that is no longer offered, and shows it again when it comes back", async () => {
    stub(["a.gguf"], [instance("openai", { pinnedModels: ["gpt-x"] })]);
    render(<Starred initial={["gone.gguf", "@openai/gpt-x"]} />);
    const favorites = await screen.findByRole("group", { name: en("favoriteModels") });
    await waitFor(() => expect(rowNames(favorites)).toEqual(["@openai/gpt-x"]));

    cleanup();
    stub(["a.gguf"], [instance("openai", { pinnedModels: [] })]);
    render(<Starred initial={["gone.gguf", "@openai/gpt-x"]} />);
    await screen.findByText("a");
    await waitFor(() => expect(screen.queryByText("gpt-x")).toBeNull());
    expect(favoritesGroup()).toBeNull();

    cleanup();
    stub(["a.gguf", "gone.gguf"], []);
    render(<Starred initial={["gone.gguf", "@openai/gpt-x"]} />);
    await waitFor(() => expect(rowNames(favoritesGroup()!)).toEqual(["gone.gguf"]));
  });

  it("drops the Favorites section while searching, puts matching favorites first, and still stars", async () => {
    stub(["a.gguf", "b.gguf"], [instance("openai", { pinnedModels: ["m1", "m2", "m3", "m4", "m5", "m6", "zeta"] })]);
    render(<Starred initial={["@openai/m5"]} />);
    await screen.findByRole("group", { name: en("favoriteModels") });
    const search = await screen.findByLabelText(en("searchModelsPlaceholder"));
    fireEvent.change(search, { target: { value: "m" } });

    expect(favoritesGroup()).toBeNull();
    const openai = screen.getByRole("group", { name: "Label openai" });
    expect(rowNames(openai)).toEqual(["@openai/m5", "@openai/m1", "@openai/m2", "@openai/m3", "@openai/m4", "@openai/m6"]);

    fireEvent.click(star(openai, "@openai/m2"));
    expect(star(openai, "@openai/m2").getAttribute("aria-pressed")).toBe("true");
    expect(rowNames(openai).slice(0, 2)).toEqual(["@openai/m2", "@openai/m5"]);
  });

  it("counts each model once toward the search threshold", async () => {
    stub(["a.gguf", "b.gguf"], [instance("openai", { pinnedModels: ["m1", "m2", "m3", "m4", "m5", "m6"] })]);
    render(<Starred initial={["a.gguf", "@openai/m1"]} />);
    await screen.findByText("m6");
    expect(screen.queryByLabelText(en("searchModelsPlaceholder"))).toBeNull();
  });

  it("moves between rows with the arrow keys, and across to a row's star and back", async () => {
    stub(["a.gguf", "b.gguf"], [instance("openai", { pinnedModels: ["m1", "m2", "m3", "m4", "m5", "m6", "zeta"] })]);
    render(<Starred initial={["@openai/m2"]} />);
    const favorites = await screen.findByRole("group", { name: en("favoriteModels") });
    const search = screen.getByLabelText(en("searchModelsPlaceholder"));
    search.focus();

    fireEvent.keyDown(search, { key: "ArrowDown" });
    expect(document.activeElement).toBe(pick(favorites, "@openai/m2"));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(document.activeElement?.getAttribute("data-model-choice")).toBe("a.gguf");
    fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
    expect(document.activeElement).toBe(pick(favorites, "@openai/m2"));

    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    expect(document.activeElement).toBe(star(favorites, "@openai/m2"));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(document.activeElement?.getAttribute("data-model-choice")).toBe("a.gguf");
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
    expect(document.activeElement?.getAttribute("data-model-choice")).toBe("a.gguf");

    fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
    fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
    expect(document.activeElement).toBe(search);
    // Enter and Space stay with the button, which picks or stars on its own.
    expect(fireEvent.keyDown(pick(favorites, "@openai/m2"), { key: "Enter" })).toBe(true);
  });

  it("keeps focus in the list when a favorite's own star removes its row", async () => {
    stub(["a.gguf", "b.gguf", "c.gguf"], []);
    render(<Starred initial={["a.gguf", "b.gguf"]} />);
    const favorites = await screen.findByRole("group", { name: en("favoriteModels") });
    await waitFor(() => expect(rowNames(favorites)).toEqual(["a.gguf", "b.gguf"]));

    star(favorites, "a.gguf").focus();
    fireEvent.click(star(favorites, "a.gguf"));
    await waitFor(() => expect(document.activeElement).toBe(star(favorites, "b.gguf")));

    // The last favorite gone, the list is flat again and focus lands on the same model's star.
    fireEvent.click(star(favorites, "b.gguf"));
    expect(favoritesGroup()).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(star(document.body, "b.gguf")));
  });
});

describe("favorites in the composer", () => {
  it("star a model while the model menu stays open", async () => {
    stub(["a.gguf", "b.gguf"], []);
    render(<ComposerPreview model="a.gguf" />);
    fireEvent.click(screen.getByRole("button", { name: "a" }));
    const dialog = await screen.findByRole("dialog", { name: en("model") });
    await within(dialog).findByText("b");

    const toggle = star(dialog, "b.gguf");
    fireEvent.pointerDown(toggle);
    fireEvent.click(toggle);

    expect(screen.getByRole("dialog", { name: en("model") })).toBe(dialog);
    const favorites = within(dialog).getByRole("group", { name: en("favoriteModels") });
    expect(rowNames(favorites)).toEqual(["b.gguf"]);
  });
});
