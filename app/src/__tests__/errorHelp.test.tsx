// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import ChatScreen from "../ChatScreen";
import ErrorHelpButton from "../chat/ErrorHelpButton";
import { ErrorHelpContext, errorHelp, failedProvider, type ErrorHelp } from "../chat/errorHelp";
import { engineFailure, imageFailure } from "../ai/engineErrors";
import { defaultSettings } from "../app/settings";
import { translate } from "../i18n";
import { translations } from "../translations";
import table from "../../../shared/errors/engine.json";
import type { ChatSession, Message, ProviderInstance } from "../types";

const ANTHROPIC = { id: "anthropic", type: "anthropic", label: "Anthropic", kind: "cloud" } as ProviderInstance;
const CLAUDE = { id: "claude-1", type: "claude", label: "Claude", kind: "account" } as ProviderInstance;

function stubProviders(instances: ProviderInstance[]) {
  Object.assign(window, { draggy: { providers: { list: async () => instances } } });
}

afterEach(() => {
  cleanup();
  document.documentElement.lang = "en";
  Reflect.deleteProperty(window, "draggy");
});

const failure = (kind: string, provider: string) => engineFailure({ kind, params: { provider, text: "no" } }, { markdown: true });

const failed = (error: string): Partial<Message> => ({ content: "", failed: true, errorKind: "unknown", error });

function mount(reply: string | Partial<Message>) {
  const chat: ChatSession = {
    id: "c1",
    title: "Chat",
    updatedAt: 0,
    isGenerating: false,
    messages: [
      { id: "m1", role: "user", content: "Fix the parser" },
      { id: "m2", role: "assistant", content: "Done", ...(typeof reply === "string" ? failed(reply) : reply) },
    ],
  };
  const onOpenSettings = vi.fn();
  const onRegenerate = vi.fn();
  const noop = () => {};
  render(
    <ChatScreen
      model="@anthropic/claude"
      chat={chat}
      surface="chat"
      settings={defaultSettings}
      onPatchSettings={noop}
      onSendMessage={noop}
      onRegenerate={onRegenerate}
      onSwitchVersion={noop}
      onEditMessage={noop}
      onStopGeneration={noop}
      onContinueGeneration={noop}
      onSelectModel={noop}
      onOpenSettings={onOpenSettings}
      onNewChat={noop}
    />,
  );
  return { onOpenSettings, onRegenerate };
}

const choices = () => within(screen.getByRole("alert")).getAllByRole("button").map((button) => button.textContent);

describe("a failed reply that names a place in the app", () => {
  it("opens the settings of the provider that refused the key", async () => {
    stubProviders([CLAUDE, ANTHROPIC]);
    const { onOpenSettings } = mount(failure("provider-invalid-key", "Anthropic"));
    fireEvent.click(screen.getByRole("button", { name: "Open provider settings" }));
    await waitFor(() => expect(onOpenSettings).toHaveBeenCalledWith("providers", { provider: "anthropic" }));
  });

  it("leads a signed-out plan to its sign-in", async () => {
    stubProviders([ANTHROPIC, CLAUDE]);
    const { onOpenSettings } = mount(failure("account-signed-out", "Claude"));
    fireEvent.click(screen.getByRole("button", { name: "Sign in again" }));
    await waitFor(() => expect(onOpenSettings).toHaveBeenCalledWith("providers", { provider: "claude-1" }));
  });

  it.each(["provider-no-credit", "account-limit-reached"])("offers another model before Retry after %s", (kind) => {
    const { onRegenerate } = mount(failure(kind, "Anthropic"));
    expect(choices().slice(0, 2)).toEqual(["Choose another model", "Retry"]);

    expect(screen.queryByRole("dialog", { name: "Model" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Choose another model" }));
    expect(screen.getByRole("dialog", { name: "Model" })).toBeTruthy();
    expect(onRegenerate).not.toHaveBeenCalled();
  });

  it("keeps Retry first when the failure can pass", () => {
    mount(failure("provider-silent", "Anthropic"));
    expect(choices().slice(0, 2)).toEqual(["Retry", "Choose another model"]);
  });

  it("offers Retry alone when the text names no place", () => {
    mount(failure("provider-unreachable", "Anthropic"));
    expect(choices().slice(0, 1)).toEqual(["Retry"]);
    expect(screen.queryByRole("button", { name: /provider settings|another model|Sign in/ })).toBeNull();
  });
});

describe("other places in a chat that name one in the app", () => {
  it("puts the button beside a note about hooks", () => {
    const { onOpenSettings } = mount({ content: translations.en.hooksUntrustedNotice, notice: "hook_note" });
    const note = screen.getByTestId("hook-notice").parentElement!;
    fireEvent.click(within(note).getByRole("button", { name: "Open Hooks" }));
    expect(onOpenSettings).toHaveBeenCalledWith("hooks");
  });

  it("puts the button on the card of a picture that failed", () => {
    const error = imageFailure({ code: "E_MODEL_MISSING" });
    const { onOpenSettings } = mount({
      steps: [{ id: "s1", type: "image", content: "a fox", isComplete: true, image: { prompt: "a fox", status: "error", error } }],
    });
    fireEvent.click(screen.getByRole("button", { name: "Open Models" }));
    expect(screen.getByText(error)).toBeTruthy();
    expect(onOpenSettings).toHaveBeenCalledWith("models");
  });
});

describe("the way out of a failure", () => {
  const shown = (text: string) => {
    const openSettings = vi.fn();
    render(
      <ErrorHelpContext.Provider value={{ model: "", openSettings }}>
        <ErrorHelpButton text={text} t={(key) => translate("en", key)} />
      </ErrorHelpContext.Provider>,
    );
    return openSettings;
  };

  it("opens Models for an image engine or model that is missing, in the language it was written in", () => {
    document.documentElement.lang = "fr";
    const openSettings = shown(imageFailure({ code: "E_ENGINE_MISSING" }));
    fireEvent.click(screen.getByRole("button", { name: "Open Models" }));
    expect(openSettings).toHaveBeenCalledWith("models");
  });

  it("opens Hooks for a hook that needs trust or a fix", () => {
    const openSettings = shown(`format.sh failed. ${translations.en.hookFixInSettings}`);
    fireEvent.click(screen.getByRole("button", { name: "Open Hooks" }));
    expect(openSettings).toHaveBeenCalledWith("hooks");
  });

  it("draws nothing where there is no model menu or no way to settings", () => {
    shown(failure("provider-no-credit", "Anthropic"));
    render(<ErrorHelpButton text={failure("provider-invalid-key", "Anthropic")} t={(key) => key} />);
    expect(screen.queryAllByRole("button")).toEqual([]);
  });

  it("finds the provider by the longest name in the text, the model's own first", () => {
    const work = { ...ANTHROPIC, id: "anthropic-2", label: "Anthropic Work" };
    expect(failedProvider("Anthropic Work did not accept", "@anthropic/m", [ANTHROPIC, work])).toBe("anthropic-2");
    expect(failedProvider("Anthropic did not accept", "@second/m", [ANTHROPIC, { ...ANTHROPIC, id: "second" }])).toBe("second");
    expect(failedProvider("The provider did not accept", "@anthropic/m", [CLAUDE])).toBe("anthropic");
  });
});

/** The places a failure text can name, and the buttons that lead there. */
const PLACES: [RegExp, ErrorHelp[]][] = [
  [/another model|model menu/, ["pickModel"]],
  [/Settings, under Providers|Settings → Providers/, ["provider", "signIn"]],
  [/Settings, under Models/, ["models"]],
  [/Settings > Hooks/, ["hooks"]],
];

describe("every failure text that names a place in the app", () => {
  const texts = Object.entries(translations.en).filter(
    ([key, text]) => /^(engine|provider|account|imageError|hook)[A-Z]|^hooksUntrusted/.test(key) && /in Settings|another model|model menu/.test(text),
  );

  it.each(texts)("has a button to that place: %s", (key, text) => {
    const slug = [...Object.values(table.byKind), ...table.byText].find((entry) => entry.key === key.replace(/Until$/, ""))?.slug;
    const fitting = PLACES.filter(([names]) => names.test(text)).flatMap(([, help]) => help);
    expect(fitting).toContain(errorHelp(slug ? `${text} https://docs.draggy.org/error#${slug}` : text));
  });
});
