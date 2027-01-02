import { chatEndpoint, isAux, isRemote, providerOf, remoteModelInfo } from "../ai/providers";
import { ggufModelName } from "../ai/engineAdapter";
import { NAME_MIN_SPEED, NAME_START, NAME_TOKENS, nameMessages, nameQuestion, readName, type FirstExchange } from "../chat/chatName";
import { loggedFetch, swallowed } from "../logger";
import { NAMEABLE, isOwnNetwork } from "../providers/providerFacts";
import { budgetVerdict } from "../stats/budgetGuard";
import { turnPricer } from "../stats/pricing";
import { readTokenUsage, type TokenUsage } from "../stats/tokenUsage";
import { safeJsonParse } from "../utils";
import { askAtChatEnd, askAtServerChatEnd, type TurnInput } from "./agentLoop";

interface Asked {
  text: string;
  promptTokens: number;
  responseTokens: number;
  responseMs: number;
  passUsage?: TokenUsage[];
}

/** Where a model runs. A company answers many at once. A server of the person's own may hold one prompt, as the built-in
 * engine does. Null for an address on the internet that says neither: a whole chat sent there again may cost money. */
async function placeOf(model: string): Promise<"company" | "own" | null> {
  const instances = (await window.draggy?.providers?.list?.().catch(swallowed("chat", "the chat keeps its first name", []))) ?? [];
  const instance = instances.find((one) => one.id === providerOf(model));
  if (!instance) return null;
  if (instance.kind === "local") return "own";
  if (NAMEABLE.has(instance.type)) return isOwnNetwork(instance.baseUrl) ? "own" : null;
  return "company";
}

/** The name without the label and the marks a model likes to put around one. */
const unwrapped = (text: string) =>
  text
    .trim()
    .replace(/^topic\s*[:：]\s*/iu, "")
    .replace(/^(["“«„*]+)([^"“”«»„*]+)["”»“*]+\.?$/u, "$2");

/** A small request with a prompt of its own, to the provider that answered the chat. A model that would think first is
 * not asked: the thoughts use up the limit and are paid for, and no name comes. */
async function askProvider(model: string, exchange: FirstExchange, signal: AbortSignal): Promise<Asked | null> {
  const info = await remoteModelInfo(model);
  if (!info?.answersAtOnce || signal.aborted) return null;
  // Models that never think may refuse the switch.
  const switchable = info.capabilities.includes("thinking") || info.override?.thinking === false;
  const response = await loggedFetch(chatEndpoint(model), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      model: ggufModelName(model),
      stream: false,
      max_tokens: NAME_TOKENS,
      messages: nameMessages(exchange.question, exchange.answer),
      ...(switchable ? { think: false } : {}),
      draggy_once: true,
    }),
    signal,
  });
  if (!response.ok) return null;
  const body = safeJsonParse<{
    choices?: { message?: { content?: string | null } }[];
    usage?: { prompt_tokens?: number; completion_tokens?: number; draggy_usage?: unknown };
  }>(await response.text());
  const split = readTokenUsage(body?.usage?.draggy_usage);
  return {
    text: body?.choices?.[0]?.message?.content ?? "",
    promptTokens: Number(body?.usage?.prompt_tokens) || 0,
    responseTokens: Number(body?.usage?.completion_tokens) || 0,
    responseMs: 0,
    ...(split ? { passUsage: [split] } : {}),
  };
}

/** Asks once for the name of a chat after its first answer. Null keeps the name it has: too slow, too busy, over budget,
 * refused or no good. It writes to Usage as spending, never as a reply. `isLatest` says that no other chat was answered
 * since: an engine or a server of the person's own then still holds this one's prompt, and is not asked otherwise. */
export async function askForChatName(
  input: TurnInput,
  chatId: string,
  exchange: FirstExchange,
  signal: AbortSignal,
  isLatest = true,
): Promise<string | null> {
  const { model } = input;
  if (isAux(model)) return null;
  let asked: Asked | null;
  if (!isRemote(model)) {
    if (!isLatest || exchange.speed < NAME_MIN_SPEED) return null;
    asked = await askAtChatEnd(input, nameQuestion(exchange.question), NAME_START, NAME_TOKENS, signal);
  } else {
    const place = await placeOf(model);
    if (!place || (await budgetVerdict(model, input.settings.budgets)) || signal.aborted) return null;
    if (place === "company") asked = await askProvider(model, exchange, signal);
    else {
      if (!isLatest || exchange.speed < NAME_MIN_SPEED) return null;
      asked = await askAtServerChatEnd(input, nameQuestion(exchange.question), NAME_TOKENS, signal);
      if (asked) asked.text = unwrapped(asked.text);
    }
  }
  if (!asked) return null;

  const { text, ...used } = asked;
  const cost = await turnPricer.price(model, used).catch(swallowed("chat", "the request is kept without a price"));
  void window.draggy?.metrics
    ?.record({
      recordedAt: Date.now(),
      workspaceId: input.workspaceId,
      chatId,
      model,
      promptTokens: used.promptTokens,
      responseTokens: used.responseTokens,
      responseMs: used.responseMs,
      firstTokenMs: null,
      loadMs: 0,
      taskMs: 0,
      loops: 1,
      tools: {},
      background: true,
      ...cost,
    })
    .catch(swallowed("chat", "the main process already logged this call"));
  return signal.aborted ? null : readName(text, exchange.question, exchange.answer);
}
