import { chatEndpoint, isAux, isRemote, providerOf, remoteModelInfo } from "../ai/providers";
import { ggufModelName } from "../ai/engineAdapter";
import { NAME_MIN_SPEED, NAME_START, NAME_TOKENS, nameMessages, nameQuestion, readName, type FirstExchange } from "../chat/chatName";
import { loggedFetch, swallowed } from "../logger";
import { NAMEABLE } from "../providers/providerFacts";
import { budgetVerdict } from "../stats/budgetGuard";
import { turnPricer } from "../stats/pricing";
import { readTokenUsage, type TokenUsage } from "../stats/tokenUsage";
import { safeJsonParse } from "../utils";
import { askAtChatEnd, type TurnInput } from "./agentLoop";

interface Asked {
  text: string;
  promptTokens: number;
  responseTokens: number;
  responseMs: number;
  passUsage?: TokenUsage[];
}

/** Whether a model runs at a company that answers many at once. A server of the person's own may hold one prompt, as
 * the built-in engine does, and nothing here can tell. */
async function answersManyAtOnce(model: string): Promise<boolean> {
  const instances = (await window.draggy?.providers?.list?.().catch(swallowed("chat", "the chat keeps its first name", []))) ?? [];
  const instance = instances.find((one) => one.id === providerOf(model));
  return instance !== undefined && instance.kind !== "local" && !NAMEABLE.has(instance.type);
}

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
 * refused or no good. It writes to Usage as spending, never as a reply. */
export async function askForChatName(input: TurnInput, chatId: string, exchange: FirstExchange, signal: AbortSignal): Promise<string | null> {
  const { model } = input;
  if (isAux(model)) return null;
  let asked: Asked | null;
  if (!isRemote(model)) {
    if (exchange.speed < NAME_MIN_SPEED) return null;
    asked = await askAtChatEnd(input, nameQuestion(exchange.question), NAME_START, NAME_TOKENS, signal);
  } else {
    if (!(await answersManyAtOnce(model)) || (await budgetVerdict(model, input.settings.budgets)) || signal.aborted) return null;
    asked = await askProvider(model, exchange, signal);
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
