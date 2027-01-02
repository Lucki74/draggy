/** Which engine a model reference points at. A name starting with `@` is a provider's model and never
 * reaches the built-in engine; anything else is a GGUF file, as every saved setting already is. */

export type ModelRef =
  | { kind: "builtin"; file: string }
  | { kind: "remote"; instanceId: string; modelId: string; valid: boolean };

import type { EffortLevel, Message, ProviderCapability, ProviderInstance, ProviderModel } from "../types";
import type { PromptProfile } from "../prompts";
import { logSwallow, swallowed } from "../logger";
import { callAsPage } from "../platform/page";

/** What a provider hands back to be sent again later, tagged with the instance it belongs to. */
export interface ProviderState {
  instanceId: string;
  state: unknown;
}

/** The gateway every model request goes through, built-in or remote; the body's model says which. */
export const CHAT_ENDPOINT = "draggy-ai://chat";

export function parseRef(model: string): ModelRef {
  const name = String(model ?? "");
  if (!name.startsWith("@")) return { kind: "builtin", file: name.replace(/^gguf:/, "") };

  // The model id may itself hold "/" or ":", so only the first slash separates the two.
  const slash = name.indexOf("/");
  const instanceId = slash === -1 ? name.slice(1) : name.slice(1, slash);
  const modelId = slash === -1 ? "" : name.slice(slash + 1);
  return { kind: "remote", instanceId, modelId, valid: instanceId.length > 0 && modelId.length > 0 };
}

export function isRemote(model: string): boolean {
  return parseRef(model).kind === "remote";
}

/** The prefix of a model the auxiliary engine serves: `aux:<file>`. It has its own server next to the main one. */
export const AUX_PREFIX = "aux:";
/** The window the auxiliary engine loads its model at. Mirrors `AUX_CONTEXT` in core/crates/agent. */
export const AUX_CONTEXT = 16384;

/** The model runs on the auxiliary engine, so the main engine is never started or swapped for it. */
export function isAux(model: string): boolean {
  return String(model ?? "").startsWith(AUX_PREFIX);
}

/** The provider instance a remote model belongs to; null for the built-in engine. */
export function providerOf(model: string): string | null {
  const ref = parseRef(model);
  return ref.kind === "remote" ? ref.instanceId : null;
}

export function chatEndpoint(_model: string): string {
  return CHAT_ENDPOINT;
}

const PROVIDER_CAPABILITIES: ProviderCapability[] = ["tools", "vision", "thinking"];

/** What nobody has settled about a model. A list saved before Draggy asked that question settles only its yeses. */
export function unsettledCapabilities(model: Pick<ProviderModel, "capabilities" | "unknown">): string[] {
  return model.unknown ?? PROVIDER_CAPABILITIES.filter((flag) => !model.capabilities.includes(flag));
}

/** A provider's model as its provider lists it; null when the provider is gone, off or unreachable. */
export async function remoteModelInfo(model: string): Promise<(ProviderModel & { promptProfile: PromptProfile; sceneExample: boolean }) | null> {
  const ref = parseRef(model);
  if (ref.kind !== "remote" || !ref.valid || typeof window === "undefined") return null;
  try {
    const api = window.draggy?.providers;
    // The instance only picks the prompt; a failed lookup costs the full prompt, never the model's info.
    const [answer, instances] = await Promise.all([api?.models(ref.instanceId), api?.list?.().catch(swallowed("ai", "the prompt is built without instance info", []))]);
    const found = answer?.success ? answer.models.find((m) => m.id === ref.modelId) : undefined;
    const instance = instances?.find((item) => item.id === ref.instanceId);
    return found ? { ...found, promptProfile: promptProfileFor(model, instance, found), sceneExample: needsSceneExample(found.id, instance) } : null;
  } catch (error) {
    logSwallow("ai", error, "prompt profile lookup failed, default profile used");
    return null;
  }
}

/** The user picked a level: it is sent again even if the model refused it lately. */
export function levelPicked(model: string, level: EffortLevel): void {
  if (!isRemote(model)) return;
  void window.draggy?.providers?.levelPicked?.(model, level).catch(swallowed("ai", "a refused level stays left out for a day"));
}

const LARGE_CONTEXT = 65536;
const LARGE_PARAMETERS_B = 30;

/** Which system prompt a model gets: the instance's choice, else `full` for the cloud and for a local
 * server's large model, and `compact` for everything else, the built-in engine always. */
export function promptProfileFor(
  model: string,
  instance: Pick<ProviderInstance, "kind" | "promptProfile"> | null | undefined,
  listed: Pick<ProviderModel, "id" | "contextLength"> | null | undefined,
): PromptProfile {
  if (!isRemote(model) || !instance) return "compact";
  if (instance.promptProfile && instance.promptProfile !== "auto") return instance.promptProfile;
  if (instance.kind !== "local") return "full";
  return (listed?.contextLength ?? 0) >= LARGE_CONTEXT || billionsIn(listed?.id ?? model) >= LARGE_PARAMETERS_B ? "full" : "compact";
}

/** The size a model's name tells, as in `qwen3:32b`, or 0. */
function billionsIn(name: string): number {
  return Number(/(\d+(?:\.\d+)?)b(?![a-z])/i.exec(name)?.[1] ?? 0);
}

/** Whether a model is shown a whole 3D scene to draw from, however large its window is. Only a cloud's own models
 * know A-Frame well enough without, and of those not the ones whose name says they are small. */
export function needsSceneExample(modelId: string, instance: Pick<ProviderInstance, "kind" | "type"> | null | undefined): boolean {
  if (!instance || instance.kind === "local" || instance.type === "custom") return true;
  const billions = billionsIn(modelId);
  return billions > 0 && billions < LARGE_PARAMETERS_B;
}

export interface ModelGroup {
  instanceId: string;
  label: string;
  kind: ProviderInstance["kind"];
  /** The catalog id, which names its logo. */
  type: string;
  /** It answered just now and has the key it needs, so a message to it would get through. */
  ready: boolean;
  models: ProviderModel[];
}

/** Every enabled provider's ticked models, under its label; the engine's own come from `listInstalledModels`.
 * A ticked model its listing lacks still shows, knowing nothing, so an offline provider keeps its place. */
export async function listAllModels(options: { listedOnly?: boolean } = {}): Promise<ModelGroup[]> {
  const api = typeof window === "undefined" ? undefined : window.draggy?.providers;
  if (!api) return [];
  const instances = (await api.list().catch(swallowed("ai", "no provider instances listed", []))).filter((instance) => instance.enabled);
  return Promise.all(
    instances.map(async (instance) => {
      const answer = await api.models(instance.id).catch(swallowed("ai", "the main process already logged this call", null));
      const listed = answer?.success ? answer.models : [];
      const ready = Boolean(answer?.success) && (instance.hasKey || !instance.needsKey);
      // Setup starts on the first model it offers, so once the provider has answered only listed ones count.
      // With none ticked, or every ticked one gone, it offers the listed chat models.
      if (options.listedOnly && (listed.length > 0 || instance.pinnedModels.length === 0)) {
        const ticked = instance.pinnedModels.flatMap((id) => listed.find((model) => model.id === id) ?? []);
        const models = ticked.length > 0 ? ticked : listed.filter((model) => !model.noise);
        return { instanceId: instance.id, label: instance.label, kind: instance.kind, type: instance.type, ready, models };
      }
      const models = instance.pinnedModels.map(
        (id) =>
          listed.find((model) => model.id === id) ?? {
            id,
            ref: `@${instance.id}/${id}`,
            contextLength: null,
            maxOutputTokens: null,
            capabilities: ["completion"],
            cloud: instance.kind !== "local",
            pinned: true,
            noise: false,
            override: null,
          },
      );
      return { instanceId: instance.id, label: instance.label, kind: instance.kind, type: instance.type, ready, models };
    }),
  );
}

/** The engine gets no provider fields, so its bodies stay byte-identical; a provider gets only the
 * states its own instance wrote, so a switch away and back sends the older ones again. The mark of a pinned message is
 * for fitting the window and goes to neither. */
export function scopeToTarget<M extends { provider_state?: ProviderState; draggy_ref?: DraggyRef; pinned?: boolean }>(
  messages: M[],
  model: string,
): M[] {
  const instance = providerOf(model);
  return messages.map((message) => {
    const foreign = message.provider_state !== undefined && message.provider_state.instanceId !== instance;
    const engine = instance === null && message.draggy_ref !== undefined;
    if (!foreign && !engine && message.pinned === undefined) return message;
    const kept = { ...message };
    if (foreign) delete kept.provider_state;
    if (engine) delete kept.draggy_ref;
    delete kept.pinned;
    return kept;
  });
}

/** Which stored message a wire message is, so a stateful provider can tell what its thread has seen. */
export interface DraggyRef {
  id: string;
  hash: string;
}

/** Over the message as stored, never the wire: the time note and skill text change every turn and
 * would make each turn's history look rewritten. */
export async function draggyRef(message: Message): Promise<DraggyRef> {
  const attachments = (message.attachments ?? []).map(({ name, type, content }) => [name, type, content]);
  const bytes = new TextEncoder().encode(JSON.stringify([message.role, message.content ?? "", attachments]));
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return { id: message.id, hash: Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("") };
}

/** Where the chat gateway listens and the token it wants on every request. */
export interface GatewayInfo {
  url: string;
  token: string;
}

/** Every `draggy-ai://` route: chat, and the engine-only completions, tokenize and apply-template. */
const GATEWAY_SCHEME = "draggy-ai://";

/** Points a gateway request at the gateway with its bearer token. Other URLs pass through untouched. */
export function gatewayRequest(
  input: string,
  init: RequestInit | undefined,
  info: GatewayInfo,
): [string, RequestInit] {
  if (!input.startsWith(GATEWAY_SCHEME)) return [input, init ?? {}];
  const headers = new Headers(init?.headers);
  headers.set("Authorization", `Bearer ${info.token}`);
  return [`${info.url}/${input.slice(GATEWAY_SCHEME.length)}`, { ...init, headers }];
}

let gatewayInstalled = false;

/** In the Tauri shell, fetches the gateway's address once and routes gateway requests through it. */
export function installChatGateway(): void {
  if (gatewayInstalled || typeof window === "undefined" || !("__TAURI_INTERNALS__" in window)) return;
  gatewayInstalled = true;
  const original = window.fetch.bind(window);
  const info = callAsPage<GatewayInfo>("gateway_info");
  info.catch(swallowed("gateway", "chat gateway address unavailable", null));
  window.fetch = async (input: RequestInfo | URL, init?: RequestInit) => {
    const text = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    if (!text.startsWith(GATEWAY_SCHEME)) return original(input, init);
    const [url, rest] = gatewayRequest(text, init, await info);
    return original(url, rest);
  };
}

installChatGateway();
