// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { RoutingModes } from "../providers/RoutingModes";
import { RoutingPanel } from "../providers/RoutingPanel";
import { NEUTRAL } from "../providers/routing";
import { useProviders } from "../providers/useProviders";
import { translations } from "../translations";
import type { ProviderInstance, ProviderModel, RoutingRules } from "../types";

const en = (key: string) => translations.en[key];
const MODEL = "deepseek/deepseek-v3.2";

/** A fake main holding one OpenRouter account, answering the way the registry does. */
function stubMain(routing?: RoutingRules) {
  let kept = { id: "openrouter", type: "openrouter", label: "OpenRouter", pinnedModels: [MODEL], modelOverrides: {}, routing } as unknown as ProviderInstance;
  const api = {
    list: vi.fn(async () => [{ ...kept }]),
    catalog: vi.fn(async () => []),
    update: vi.fn(async (_id: string, patch: Partial<ProviderInstance>): Promise<unknown> => {
      kept = { ...kept, ...patch };
      return { success: true, instance: kept };
    }),
    hosts: vi.fn(async (): Promise<unknown> => ({ success: true, hosts: [{ slug: "deepinfra", name: "DeepInfra" }, { slug: "together", name: "Together" }] })),
  };
  (window as unknown as { draggy: unknown }).draggy = { providers: api };
  return { api, rules: () => kept.routing as RoutingRules };
}

const models = [{ id: MODEL, name: "DeepSeek V3.2", pinned: true }, { id: "other/model", name: "Other", pinned: false }] as unknown as ProviderModel[];

function Panel() {
  const providers = useProviders({ scanOnOpen: false });
  const instance = providers.instances[0];
  return instance ? <RoutingPanel instance={instance} models={models} providers={providers} t={en} /> : null;
}

const open = async () => {
  render(<Panel />);
  await screen.findByRole("region", { name: en("routing") });
};
const radio = (group: string, option: string) => within(screen.getByRole("radiogroup", { name: en(group) })).getByRole("radio", { name: en(option) });
const checked = (group: string, option: string) => radio(group, option).getAttribute("aria-checked") === "true";
const choose = (select: string, option: string) => {
  fireEvent.click(screen.getByRole("combobox", { name: en(select) }));
  fireEvent.click(screen.getByRole("option", { name: new RegExp(`^${option}`) }));
};

afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("rules this version cannot read", () => {
  const instance = { id: "openrouter", type: "openrouter", label: "OpenRouter", pinnedModels: [], routingUnread: true } as unknown as ProviderInstance;

  it("are named in the panel, which offers nothing that could replace them", () => {
    stubMain();
    render(<RoutingPanel instance={instance} models={models} providers={{} as ReturnType<typeof useProviders>} t={en} />);
    expect(screen.getByRole("status").textContent).toBe(en("routingUnread"));
    expect(screen.queryByRole("switch")).toBeNull();
    expect(screen.queryByRole("radio")).toBeNull();
  });

  it("offer no mode in the model picker", () => {
    stubMain();
    render(<RoutingModes instance={instance} model={`@openrouter/${MODEL}`} t={en} />);
    expect(screen.queryByRole("group")).toBeNull();
  });
});

describe("the routing panel", () => {
  it("saves the picked mode and shows the tier it stands for", async () => {
    const { rules } = stubMain();
    await open();
    expect(checked("routingMode", "routingMode_balanced")).toBe(true);
    fireEvent.click(radio("routingMode", "routingMode_nitro"));
    expect(checked("routingTier", "routingTier_priority")).toBe(true);
    await waitFor(() => expect(rules().defaults.mode).toBe("nitro"));
  });

  it("turns to Custom when the tier or the order is changed, keeping the other", async () => {
    const { rules } = stubMain();
    await open();
    fireEvent.click(radio("routingMode", "routingMode_nitro"));
    fireEvent.click(radio("routingTier", "routingTier_flex"));
    expect(checked("routingMode", "routingMode_custom")).toBe(true);
    await waitFor(() => expect(rules().defaults).toMatchObject({ mode: "custom", serviceTier: "flex", sort: "throughput" }));
  });

  it("builds quick clicks on each other while the first save is still on its way", async () => {
    const { rules } = stubMain();
    await open();
    fireEvent.click(screen.getByRole("switch", { name: en("routingZdr") }));
    fireEvent.click(screen.getByRole("switch", { name: en("routingTraining") }));
    fireEvent.click(screen.getByRole("button", { name: "fp8" }));
    await waitFor(() => expect(rules().defaults).toMatchObject({ zdr: true, allowTraining: false, quantizations: ["fp8"] }));
  });

  it("gives a model rules of its own and puts it back on the defaults", async () => {
    const { rules } = stubMain();
    await open();
    choose("routingScope", "DeepSeek V3.2");
    fireEvent.click(radio("routingMode", "routingMode_flex"));
    await waitFor(() => expect(rules().models?.[MODEL].mode).toBe("flex"));
    expect(rules().defaults.mode).toBe("balanced");
    fireEvent.click(screen.getByRole("button", { name: en("routingUseDefaults") }));
    await waitFor(() => expect(rules().models).toEqual({}));
    expect(checked("routingMode", "routingMode_balanced")).toBe(true);
  });

  it("saves a limit when the field is left and drops it when emptied", async () => {
    const { rules } = stubMain();
    await open();
    const field = () => screen.getByRole("spinbutton", { name: en("routingMaxPriceOut") });
    fireEvent.change(field(), { target: { value: "2.5" } });
    fireEvent.blur(field());
    await waitFor(() => expect(rules().defaults.maxPriceOut).toBe(2.5));
    fireEvent.change(field(), { target: { value: "" } });
    fireEvent.blur(field());
    await waitFor(() => expect(rules().defaults.maxPriceOut).toBeUndefined());
  });

  it("asks for the hosts only once their list is opened, and keeps the order they are put in", async () => {
    const { api, rules } = stubMain();
    await open();
    choose("routingAllowedHosts", en("routingHosts_order"));
    expect(api.hosts).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: en("routingChooseHosts") }));
    fireEvent.click(await screen.findByRole("checkbox", { name: "DeepInfra" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "Together" }));
    fireEvent.click(screen.getByRole("button", { name: "Move Together up" }));
    await waitFor(() => expect(rules().defaults).toMatchObject({ hostRule: "order", hosts: ["together", "deepinfra"] }));
  });

  it("says when the hosts cannot be listed, and tries again", async () => {
    const { api } = stubMain();
    api.hosts.mockResolvedValueOnce({ success: false });
    await open();
    choose("routingAllowedHosts", en("routingHosts_only"));
    fireEvent.click(screen.getByRole("button", { name: en("routingChooseHosts") }));
    expect((await screen.findByRole("alert")).textContent).toContain(en("routingHostsFailed"));
    fireEvent.click(screen.getByRole("button", { name: en("retry") }));
    expect(await screen.findByRole("checkbox", { name: "Together" })).toBeTruthy();
  });

  it("goes back to what is stored when a save is refused", async () => {
    const { api } = stubMain();
    api.update.mockResolvedValueOnce({ success: false, error: { kind: "provider-unknown-error" } });
    await open();
    fireEvent.click(radio("routingMode", "routingMode_flex"));
    await waitFor(() => expect(checked("routingMode", "routingMode_balanced")).toBe(true));
  });
});

/** The chat's picker with the account as main last listed it. */
function Picker({ model }: { model: string }) {
  const { instances } = useProviders({ scanOnOpen: false });
  return instances[0] ? <RoutingModes instance={instances[0]} model={model} t={en} /> : null;
}

describe("the mode in the chat's model picker", () => {
  it("changes the defaults, and leaves the other rules alone", async () => {
    const { rules } = stubMain({ defaults: { ...NEUTRAL, zdr: true } });
    render(<Picker model={`@openrouter/${MODEL}`} />);
    fireEvent.click(await screen.findByRole("button", { name: en("routingMode_nitro") }));
    await waitFor(() => expect(rules()).toEqual({ defaults: { ...NEUTRAL, zdr: true, mode: "nitro" } }));
    await waitFor(() => expect(screen.getByRole("button", { name: en("routingMode_nitro") }).getAttribute("aria-pressed")).toBe("true"));
  });

  it("changes the model's own rules when it has some, web search or not", async () => {
    const { rules } = stubMain({ defaults: NEUTRAL, models: { [MODEL]: { ...NEUTRAL, mode: "custom" } } });
    render(<Picker model={`@openrouter/${MODEL}:online`} />);
    expect((await screen.findByRole("button", { name: en("routingMode_custom") })).getAttribute("aria-pressed")).toBe("true");
    await act(async () => fireEvent.click(screen.getByRole("button", { name: en("routingMode_flex") })));
    expect(rules().models?.[MODEL].mode).toBe("flex");
    expect(rules().defaults.mode).toBe("balanced");
  });
});
