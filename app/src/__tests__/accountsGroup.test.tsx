// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import ProvidersPage from "../settings/ProvidersPage";
import { accountSubtitle } from "../providers/accountSubtitle";
import { fill } from "../onboarding/text";
import { translations } from "../translations";
import type { AccountLimit, AccountProgress, AccountStatus, ProviderCatalogEntry, ProviderInstance } from "../types";

const en = (key: string) => translations.en[key];

const chatgpt: ProviderCatalogEntry = {
  id: "chatgpt", name: "ChatGPT", kind: "account", protocol: "codex", vendor: "openai", keyUrl: null, needsKey: false, available: true, baseUrl: null, editableBaseUrl: false, remote: false,
};
const openai: ProviderCatalogEntry = { ...chatgpt, id: "openai", name: "OpenAI", kind: "cloud", protocol: "openai", needsKey: true };

const account = (over: Partial<ProviderInstance> = {}): ProviderInstance => ({
  id: "chatgpt", type: "chatgpt", label: "ChatGPT", name: "ChatGPT", kind: "account", protocol: "codex", baseUrl: "", enabled: false,
  pinnedModels: [], promptProfile: "auto", modelOverrides: {}, hasKey: false, keyHint: "", needsKey: false, newModels: [], ...over,
});

function limit(over: Partial<AccountLimit>): AccountLimit {
  return { id: "five_hour", kind: "session", model: null, usedPercent: 0, resetsAt: null, windowMins: null, spend: null, ...over };
}

const PRO: AccountStatus = {
  signedIn: true, email: "me@example.com", plan: "pro",
  limits: [limit({ id: "primary", windowMins: 300, usedPercent: 23 }), limit({ id: "secondary", kind: "weekly", windowMins: 10080, usedPercent: 41.4 })],
};

/** A fake main for the account calls; `signIn` stays pending until the test settles it. */
function stubMain({ instances = [] as ProviderInstance[], status = { signedIn: false } as AccountStatus } = {}) {
  let kept = instances;
  const progress = new Set<(p: AccountProgress) => void>();
  let settle: (answer: unknown) => void = () => {};
  const api = {
    catalog: vi.fn(async () => [openai, chatgpt]),
    list: vi.fn(async () => kept.map((item) => ({ ...item }))),
    scan: vi.fn(async () => ({ success: true, servers: [] })),
    add: vi.fn(async ({ type }: { type: string }) => {
      const added = account({ id: type, type });
      kept = [...kept, added];
      return { success: true, instance: added };
    }),
    update: vi.fn(async (id: string, patch: Partial<ProviderInstance>) => {
      kept = kept.map((item) => (item.id === id ? { ...item, ...patch } : item));
      return { success: true, instance: kept.find((item) => item.id === id) };
    }),
    models: vi.fn(async (id: string) => ({
      success: true,
      models: ["gpt-5.5", "gpt-5.4"].map((model) => ({ id: model, ref: `@${id}/${model}`, capabilities: ["completion"], cloud: true, pinned: false, override: null })),
    })),
    accountStatus: vi.fn(async () => ({ success: true, status })),
    accountLimits: vi.fn(async (): Promise<unknown> => ({ success: true, limits: [] })),
    accountSignIn: vi.fn(() => new Promise((resolve) => (settle = resolve))),
    accountCancel: vi.fn(async () => ({ success: true })),
    accountSubmitCode: vi.fn(async (_id: string, code: string) => ({ success: true, accepted: code !== "stale" })),
    accountSignOut: vi.fn(async () => ({ success: true })),
    onAccountProgress: vi.fn((callback: (p: AccountProgress) => void) => {
      progress.add(callback);
      return () => progress.delete(callback);
    }),
  };
  (window as unknown as { draggy: unknown }).draggy = { providers: api };
  const emit = (p: AccountProgress) => act(() => progress.forEach((callback) => callback(p)));
  return { api, emit, settle: (answer: unknown) => act(async () => settle(answer)), listeners: () => progress.size };
}

afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

const page = () => render(<ProvidersPage engineModels={[{ name: "a.gguf", size: 1 }, { name: "b.gguf", size: 1 }, { name: "c.gguf", size: 1 }] as never} t={en} />);
/** Picks the plan in the list, which shows its sign-in or its models in the right pane. */
const pickPlan = async () => fireEvent.click(await screen.findByRole("button", { name: "ChatGPT" }));

describe("the Accounts group", () => {
  it("offers a sign-in for an account never used, reads nothing to show it, and keeps it out of the Add list", async () => {
    const { api } = stubMain();
    page();
    expect(await screen.findByText(en("groupPlans"))).toBeTruthy();
    await pickPlan();
    expect(screen.getByText(en("stateSignedOut"))).toBeTruthy();
    expect(screen.getByRole("button", { name: fill(en("signInWith"), { name: "ChatGPT" }) })).toBeTruthy();
    expect(api.accountStatus).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: en("addProvider") }));
    const added = within(screen.getByRole("region", { name: en("addProvider") }));
    expect(added.getByRole("button", { name: "OpenAI" })).toBeTruthy();
    expect(added.queryByRole("button", { name: "ChatGPT" })).toBeNull();
  });

  it("asks which way when a vendor has a plan: the plan starts its sign-in, the key adds the key provider", async () => {
    const { api } = stubMain();
    page();
    fireEvent.click(await screen.findByRole("button", { name: en("addProvider") }));
    fireEvent.click(screen.getByRole("button", { name: "OpenAI" }));
    expect(api.add).not.toHaveBeenCalled();
    expect(screen.getByText(en("planRouteBody"))).toBeTruthy();
    expect(screen.getByText(fill(en("keyRouteBody"), { name: "OpenAI" }))).toBeTruthy();
    fireEvent.click(screen.getByText(en("planRoute")));
    await waitFor(() => expect(api.accountSignIn).toHaveBeenCalledWith("chatgpt"));
    expect(api.add).toHaveBeenCalledWith({ type: "chatgpt" });

    fireEvent.click(screen.getByRole("button", { name: en("addProvider") }));
    fireEvent.click(screen.getByRole("button", { name: "OpenAI" }));
    fireEvent.click(screen.getByText(en("keyRoute")));
    await waitFor(() => expect(api.add).toHaveBeenCalledWith({ type: "openai" }));
    expect(api.accountSignIn).toHaveBeenCalledTimes(1);
  });

  it("signs in through the vendor's page, can be cancelled while waiting, and ticks what the plan offers", async () => {
    const { api, emit, settle, listeners } = stubMain();
    page();
    await pickPlan();
    fireEvent.click(await screen.findByRole("button", { name: fill(en("signInWith"), { name: "ChatGPT" }) }));
    await waitFor(() => expect(api.accountSignIn).toHaveBeenCalledWith("chatgpt"));
    expect(api.add).toHaveBeenCalledWith({ type: "chatgpt" });

    emit({ id: "chatgpt", step: "installing", percent: 40 });
    expect(screen.getByText(fill(en("installingRuntime"), { name: "ChatGPT", percent: "40" }))).toBeTruthy();
    expect(screen.getByRole("progressbar", { name: "ChatGPT" }).getAttribute("aria-valuenow")).toBe("40");
    emit({ id: "chatgpt", step: "browser", url: "https://auth.openai.com/x" });
    expect(screen.getByText(en("finishInBrowser"))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: en("cancel") }));
    expect(api.accountCancel).toHaveBeenCalledWith("chatgpt");

    await settle({ success: true, status: PRO });
    expect((await screen.findAllByText("Pro")).length).toBeGreaterThan(0);
    expect((await screen.findByRole("progressbar", { name: fill(en("usageHours"), { count: "5" }) })).getAttribute("aria-valuenow")).toBe("23");
    expect(api.update).toHaveBeenLastCalledWith("chatgpt", { enabled: true, pinnedModels: ["gpt-5.5", "gpt-5.4"] });
    expect(listeners()).toBe(0);
  });

  it("asks for the code the sign-in page shows, sends it once, and asks again when the runtime prints another address", async () => {
    const { api, emit } = stubMain();
    page();
    await pickPlan();
    fireEvent.click(await screen.findByRole("button", { name: fill(en("signInWith"), { name: "ChatGPT" }) }));
    await waitFor(() => expect(api.accountSignIn).toHaveBeenCalled());
    const url = "https://accounts.google.com/o/oauth2/auth?x=1";
    emit({ id: "chatgpt", step: "code", url });
    const field = () => screen.queryByRole("textbox", { name: en("signInCodePrompt") });
    expect((screen.getByRole("button", { name: en("confirm") }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(field()!, { target: { value: " 4/0code " } });
    fireEvent.click(screen.getByRole("button", { name: en("confirm") }));
    await waitFor(() => expect(field()).toBeNull());
    expect(api.accountSubmitCode).toHaveBeenCalledWith("chatgpt", "4/0code");

    emit({ id: "chatgpt", step: "code", url });
    fireEvent.change(field()!, { target: { value: "stale" } });
    fireEvent.keyDown(field()!, { key: "Enter" });
    await waitFor(() => expect(api.accountSubmitCode).toHaveBeenCalledTimes(2));
    expect(field()).toBeTruthy();
  });

  it("says nothing went wrong when the user cancels, and names a failure otherwise", async () => {
    const { settle } = stubMain();
    page();
    await pickPlan();
    const button = await screen.findByRole("button", { name: fill(en("signInWith"), { name: "ChatGPT" }) });
    fireEvent.click(button);
    await waitFor(() => expect(screen.getByRole("button", { name: en("cancel") })).toBeTruthy());
    await settle({ success: true, status: { signedIn: false, cancelled: true } });
    expect(screen.queryByText(en("signInFailed"))).toBeNull();

    fireEvent.click(await screen.findByRole("button", { name: fill(en("signInWith"), { name: "ChatGPT" }) }));
    await waitFor(() => expect(screen.getByRole("button", { name: en("cancel") })).toBeTruthy());
    await settle({ success: true, status: { signedIn: false, error: "denied" } });
    expect(await screen.findByText(en("signInFailed"))).toBeTruthy();
  });

  it("reads a signed-in account's status on open, and signs out from the open row", async () => {
    const { api } = stubMain({ instances: [account({ enabled: true, pinnedModels: ["gpt-5.5"] })], status: PRO });
    page();
    await waitFor(() => expect(api.accountStatus).toHaveBeenCalledTimes(1));
    fireEvent.click((await screen.findAllByRole("button", { name: "ChatGPT" }))[0]);
    expect(await screen.findByText(fill(en("signedInAs"), { email: "me@example.com" }))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: en("signOut") }));
    await waitFor(() => expect(api.accountSignOut).toHaveBeenCalledWith("chatgpt"));
    await waitFor(() => expect(api.update).toHaveBeenLastCalledWith("chatgpt", { enabled: false }));
    expect((await screen.findAllByText(en("stateSignedOut"))).length).toBeGreaterThan(0);
  });

  it("shows a signed-in account before its limits arrive, then adds them", async () => {
    const { api } = stubMain({ instances: [account({ enabled: true })], status: { signedIn: true, plan: "max" } });
    let answer: (value: unknown) => void = () => {};
    api.accountLimits.mockImplementation(() => new Promise((resolve) => (answer = resolve)));
    page();
    fireEvent.click((await screen.findAllByRole("button", { name: "ChatGPT" }))[0]);
    expect(await screen.findByText("Max")).toBeTruthy();
    await waitFor(() => expect(api.accountLimits).toHaveBeenCalledWith("chatgpt"));
    await act(async () => answer({ success: true, limits: [limit({ windowMins: 300, usedPercent: 12 })] }));
    expect((await screen.findByRole("progressbar", { name: fill(en("usageHours"), { count: "5" }) })).getAttribute("aria-valuenow")).toBe("12");
    expect(api.accountLimits).toHaveBeenCalledTimes(1);
  });

  it("does not read the limits again when the status carried them", async () => {
    const { api } = stubMain({ instances: [account({ enabled: true })], status: PRO });
    page();
    await waitFor(() => expect(api.accountStatus).toHaveBeenCalledTimes(1));
    fireEvent.click((await screen.findAllByRole("button", { name: "ChatGPT" }))[0]);
    expect(await screen.findByText("Pro")).toBeTruthy();
    expect(api.accountLimits).not.toHaveBeenCalled();
  });
});

describe("an account's subtitle", () => {
  it("shows the plan and each window, or just that it is signed in", () => {
    expect(accountSubtitle({ signedIn: true }, en)).toBe(en("signedIn"));
    expect(accountSubtitle({ signedIn: true, limits: [limit({ windowMins: 1440, usedPercent: 5 })] }, en)).toBe(`${fill(en("usageDays"), { count: "1" })} 5%`);
    const max = [
      limit({ id: "seven_day", kind: "weekly", windowMins: 10080, usedPercent: 66 }),
      limit({ id: "seven_day_fable", kind: "weekly", model: "Fable", windowMins: 10080, usedPercent: 47 }),
      limit({ id: "extra", kind: "monthly", usedPercent: 17 }),
    ];
    expect(accountSubtitle({ signedIn: true, plan: "max", limits: max }, en)).toBe(`Max · ${en("usageWeek")} 66%`);
    expect(accountSubtitle(null, en)).toBe(en("notSignedIn"));
  });
});
