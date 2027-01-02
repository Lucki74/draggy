// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { Select } from "../settings/Controls";
import { useProviderGroups, withProviderModels } from "../providers/modelOptions";
import type { ModelGroup } from "../ai/providers";
import type { ProviderModel } from "../types";

const model = (instance: string, id: string) => ({ id, ref: `@${instance}/${id}` }) as ProviderModel;
const openai: ModelGroup = { instanceId: "openai", label: "OpenAI", kind: "cloud", type: "openai", ready: true, models: [model("openai", "gpt-x")] };
const engine = [
  { id: "a.gguf", label: "a.gguf" },
  { id: "b.gguf", label: "b.gguf" },
];

afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("the preferences' model options", () => {
  it("leave the engine's alone while no provider is on", () => {
    expect(withProviderModels(engine, [], "Draggy engine")).toEqual(engine);
  });

  it("head the engine's and each provider's, and choose a provider's by its full reference", () => {
    const onChange = vi.fn();
    const options = [{ id: "", label: "Same as Chat" }, ...withProviderModels(engine, [openai], "Draggy engine")];
    render(<Select label="Model" value="" options={options} onChange={onChange} />);
    fireEvent.click(screen.getByRole("combobox", { name: "Model" }));
    const list = screen.getByRole("listbox").textContent ?? "";
    expect(list.indexOf("Draggy engine")).toBeLessThan(list.indexOf("a.gguf"));
    expect(list.indexOf("OpenAI")).toBeLessThan(list.indexOf("gpt-x"));
    expect(list.match(/Draggy engine/g)).toHaveLength(1);
    fireEvent.click(screen.getByRole("option", { name: "gpt-x" }));
    expect(onChange).toHaveBeenCalledWith("@openai/gpt-x");
  });

  it("show each model's logo before its name, and keep a row without one in line", () => {
    const options = [{ id: "", label: "Same as Chat" }, ...withProviderModels([{ id: "qwen4.gguf", label: "qwen4", model: "qwen4.gguf" }], [openai], "Draggy engine")];
    render(<Select label="Model" value="@openai/gpt-x" options={options} onChange={() => {}} />);
    const button = screen.getByRole("combobox", { name: "Model" });
    expect(button.querySelector('[data-icon="openai"]')).not.toBeNull();
    fireEvent.click(button);
    const lead = (name: string) => screen.getByRole("option", { name }).firstElementChild!;
    expect(lead("qwen4").getAttribute("data-icon")).toBe("qwen");
    expect(lead("gpt-x").getAttribute("data-icon")).toBe("openai");
    expect(lead("Same as Chat").textContent).toBe("");
  });

  it("come from the enabled providers' ticked models", async () => {
    (window as unknown as { draggy: unknown }).draggy = {
      providers: {
        list: async () => [
          { id: "openai", label: "OpenAI", kind: "cloud", enabled: true, pinnedModels: ["gpt-x"] },
          { id: "off", label: "Off", kind: "cloud", enabled: false, pinnedModels: ["y"] },
        ],
        models: async () => ({ success: true, models: [] }),
      },
    };
    const { result } = renderHook(() => useProviderGroups());
    await waitFor(() => expect(result.current.map((group) => group.label)).toEqual(["OpenAI"]));
  });

  it("offer a keyed provider's listed chat models during setup while none is ticked", async () => {
    (window as unknown as { draggy: unknown }).draggy = {
      providers: {
        list: async () => [{ id: "relay", label: "Relay", kind: "cloud", enabled: true, pinnedModels: [] }],
        models: async () => ({
          success: true,
          models: [
            { id: "a", ref: "@relay/a", noise: false },
            { id: "embed", ref: "@relay/embed", noise: true },
          ],
        }),
      },
    };
    const setup = renderHook(() => useProviderGroups(true));
    await waitFor(() => expect(setup.result.current[0]?.models.map((m) => m.id)).toEqual(["a"]));
    const settings = renderHook(() => useProviderGroups());
    await waitFor(() => expect(settings.result.current).toEqual([]));
  });

  it("start setup only on ticked models the provider still lists", async () => {
    const row = (id: string, noise = false) => ({ id, ref: `@relay/${id}`, noise });
    const setup = async (pinnedModels: string[], answer: unknown) => {
      (window as unknown as { draggy: unknown }).draggy = {
        providers: {
          list: async () => [{ id: "relay", label: "Relay", kind: "cloud", enabled: true, pinnedModels }],
          models: async () => answer,
        },
      };
      const { result } = renderHook(() => useProviderGroups(true));
      await waitFor(() => expect(result.current).toHaveLength(1));
      return result.current[0]?.models.map((m) => m.id);
    };
    const listed = { success: true, models: [row("embed", true), row("a"), row("b")] };
    expect(await setup(["gone", "b"], listed)).toEqual(["b"]);
    expect(await setup(["gone"], listed)).toEqual(["a", "b"]);
    // A provider that did not answer keeps its ticked models.
    expect(await setup(["gone"], { success: false, error: "offline" })).toEqual(["gone"]);
  });

  it("show the saved value while the options are still loading", () => {
    render(<Select label="Model" value="@relay/a" options={[]} onChange={() => {}} />);
    expect(screen.getByRole("combobox", { name: "Model" }).textContent).toContain("@relay/a");
  });
});
