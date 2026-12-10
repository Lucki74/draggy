import { useState } from "react";
import StatisticsTab from "../../stats/StatisticsTab";
import { bucketKey } from "../../stats/statistics";
import { SegmentedControl } from "../SegmentedControl";
import { translations } from "../../translations";
import { setUiLanguage } from "../../i18n";
import { rootFontSize } from "../../app/settings";
import type { AccountLimit, AccountStatus, MetricGroup, MetricSummary, MetricUnit, ProviderInstance } from "../../types";

/** The Statistics tab on fake data, one state per concept screen: pick one here or with `&stats=<state>`. */

const HOUR = 60 * 60 * 1000;
const DAY = 24 * HOUR;

interface FakeModel {
  model: string;
  kind: "billed" | "account" | "local";
  providerId: string | null;
  perDay: number;
  input: number;
  output: number;
  /** Dollars per million input and output tokens; none for local models. */
  price: [number, number];
  speed: number;
  firstMs: number;
}

const CLOUD: FakeModel[] = [
  { model: "@anthropic/claude-sonnet-4-5", kind: "billed", providerId: "anthropic", perDay: 10, input: 52_000, output: 1500, price: [1.1, 15], speed: 74.2, firstMs: 1400 },
  { model: "@openai/gpt-5-mini", kind: "billed", providerId: "openai", perDay: 5, input: 33_000, output: 1300, price: [0.25, 2], speed: 96.4, firstMs: 890 },
  { model: "@google/gemini-2.5-flash", kind: "billed", providerId: "google", perDay: 1.5, input: 30_000, output: 1400, price: [0.3, 2.5], speed: 141.7, firstMs: 680 },
];
const LOCAL: FakeModel[] = [
  { model: "qwen3.6-27b-q4_k_m.gguf", kind: "local", providerId: null, perDay: 8, input: 28_000, output: 1400, price: [0, 0], speed: 33.8, firstMs: 2300 },
  { model: "gemma-4-e4b-q8_0.gguf", kind: "local", providerId: null, perDay: 1.4, input: 6000, output: 500, price: [0, 0], speed: 88.1, firstMs: 310 },
];

function random(seed: number) {
  let state = seed;
  return () => {
    state = (state * 1_103_515_245 + 12_345) % 2_147_483_648;
    return state / 2_147_483_648;
  };
}

/** Replies spread over the hours or days from `from` to `to`, summed into the store's buckets. */
function summary(models: FakeModel[], from: number, to: number, unit: MetricUnit, seed: number): MetricSummary {
  const next = random(seed);
  const groups = new Map<string, MetricGroup>();
  const step = to - from < 7 * DAY ? HOUR : DAY;
  for (let at = from; at < to; at += step) {
    const hour = new Date(at).getHours();
    if (step === HOUR && (hour < 8 || hour > 22)) continue;
    for (const model of models) {
      const expected = step === HOUR ? model.perDay / 10 : model.perDay;
      const replies = Math.round(expected * (0.3 + next() * 1.4));
      if (replies === 0) continue;
      const key = `${bucketKey(at, unit)}|${model.model}`;
      const group = groups.get(key) ?? {
        bucket: bucketKey(at, unit), model: model.model, providerId: model.providerId, kind: model.kind, replies: 0,
        promptTokens: 0, responseTokens: 0, inputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 0,
        reasoningTokens: 0, costMicros: model.kind === "local" ? null : 0, priced: 0, estimated: false, timedReplies: 0,
        timedTokens: 0, responseMs: 0, firstTokenMs: 0, firstTokenCount: 0,
      };
      const input = replies * model.input * (0.6 + next() * 0.8);
      const output = replies * model.output * (0.6 + next() * 0.8);
      group.replies += replies;
      group.timedReplies += replies;
      group.timedTokens += Math.round(output);
      group.promptTokens += Math.round(input);
      group.responseTokens += Math.round(output);
      group.inputTokens += Math.round(input);
      group.outputTokens += Math.round(output);
      if (model.kind !== "local") {
        group.costMicros = (group.costMicros ?? 0) + Math.round(input * model.price[0] + output * model.price[1]);
        group.priced += replies;
      }
      group.responseMs += (output / model.speed) * 1000;
      group.firstTokenMs += replies * model.firstMs;
      group.firstTokenCount += replies;
      groups.set(key, group);
    }
  }
  const list = [...groups.values()];
  return { unit, firstAt: list.length ? from : null, recordedSince: null, chats: Math.round(list.reduce((sum, group) => sum + group.replies, 0) / 12.4), groups: list };
}

const limit = (over: Partial<AccountLimit>): AccountLimit => ({ id: "seven_day", kind: "weekly", model: null, usedPercent: 0, resetsAt: null, windowMins: 10_080, spend: null, ...over });

interface State {
  label: string;
  load: (now: number) => { summary: MetricSummary; recordedSince: number | null };
  claude?: AccountStatus;
  chatgpt?: AccountStatus;
}

function states(now: number): Record<string, State> {
  const friday = new Date(now);
  friday.setDate(friday.getDate() + ((5 - friday.getDay() + 7) % 7 || 7));
  friday.setHours(19, 0, 0, 0);
  const at = (ms: number) => Math.round(ms / 1000);
  const week = at(friday.getTime());
  const claude: AccountStatus = {
    signedIn: true,
    plan: "max",
    limits: [
      limit({ usedPercent: 66, resetsAt: week }),
      limit({ id: "seven_day_fable", model: "Fable", usedPercent: 47, resetsAt: week }),
      limit({ id: "extra", kind: "monthly", windowMins: null, usedPercent: 17, spend: { usedMinor: 340, limitMinor: 2000, currency: "USD", exponent: 2 } }),
    ],
  };
  const chatgpt: AccountStatus = {
    signedIn: true,
    plan: "plus",
    limits: [
      limit({ id: "primary", kind: "session", windowMins: 300, usedPercent: 12, resetsAt: at(now + 2.6 * HOUR) }),
      limit({ id: "secondary", usedPercent: 47, resetsAt: at(now + 4 * DAY) }),
    ],
  };
  const near: AccountStatus = {
    signedIn: true,
    plan: "max",
    limits: [
      limit({ id: "five_hour", kind: "session", windowMins: 300, usedPercent: 93, resetsAt: at(now + 38 * 60 * 1000) }),
      limit({ usedPercent: 81, resetsAt: week }),
      limit({ id: "seven_day_fable", model: "Fable", usedPercent: 88, resetsAt: week }),
    ],
  };
  const all = [...CLOUD, ...LOCAL];
  const month = (seed: number, models = all) => () => ({ summary: summary(models, now - 30 * DAY, now, "day", seed), recordedSince: now - 273 * DAY });
  const today = new Date(now).setHours(10, 42, 0, 0);
  return {
    month: { label: "30 days", load: month(7), claude, chatgpt },
    year: {
      label: "12 months",
      load: () => ({ summary: summary(all, now - 273 * DAY, now, "month", 9), recordedSince: now - 273 * DAY }),
      claude,
      chatgpt,
    },
    model: { label: "One model", load: month(7), claude, chatgpt },
    first: { label: "First day", load: () => ({ summary: summary([CLOUD[0], LOCAL[0]], today, now, "hour", 3), recordedSince: today }), claude },
    days4: { label: "4 days", load: () => ({ summary: summary([CLOUD[0], CLOUD[1], LOCAL[0]], now - 3.6 * DAY, now, "hour", 5), recordedSince: now - 3.6 * DAY }), chatgpt },
    local: { label: "Local only", load: month(11, LOCAL) },
    empty: { label: "No data", load: () => ({ summary: { unit: "day", firstAt: null, recordedSince: null, chats: 0, groups: [] }, recordedSince: null }) },
    near: { label: "Near limit", load: month(7), claude: near, chatgpt },
    unread: { label: "Can't read plan", load: month(7), claude: { signedIn: true, plan: "max", limitsFailed: true }, chatgpt },
  };
}

const instance = (id: string, type: string, name: string, kind: ProviderInstance["kind"]): ProviderInstance => ({
  id, type, label: name, name, kind, protocol: kind === "account" ? id : "openai", baseUrl: "", enabled: true, pinnedModels: [],
  promptProfile: "auto", modelOverrides: {}, hasKey: true, keyHint: "", needsKey: false, newModels: [],
});

/** Puts a fake bridge for this state on the window; the gallery runs outside the desktop app, so there is none. */
function install(state: State, now: number) {
  const { summary: current, recordedSince } = state.load(now);
  const instances = [
    instance("anthropic", "anthropic", "Anthropic", "cloud"),
    instance("openai", "openai", "OpenAI", "cloud"),
    instance("google", "google", "Google", "cloud"),
    ...(state.claude ? [instance("claude", "claude", "Claude", "account")] : []),
    ...(state.chatgpt ? [instance("chatgpt", "chatgpt", "ChatGPT", "account")] : []),
  ];
  const statuses: Record<string, AccountStatus | undefined> = { claude: state.claude, chatgpt: state.chatgpt };
  const bridge = (window.draggy ?? {}) as NonNullable<typeof window.draggy>;
  const fake = {
    ...bridge,
    metrics: {
      ...bridge.metrics,
      summary: async (since: number, until: number) =>
        until <= now - 1000 ? { success: true, summary: recordedSince !== null && until > recordedSince ? { ...summary(previousModels(), Math.max(since, recordedSince), until, "day", 1), recordedSince } : { ...EMPTY, recordedSince } } : { success: true, summary: { ...current, recordedSince } },
      clear: async () => ({ success: true }),
    },
    pricing: {
      ...bridge.pricing,
      table: async () => ({
        success: true,
        table: {
          version: 1,
          generatedAt: "2026-12-01",
          providers: { openrouter: { "qwen/qwen3.6-27b": { inputPerM: 0.3, outputPerM: 2.4 }, "google/gemma-4-e4b-it": { inputPerM: 0.04, outputPerM: 0.15 } } },
        },
      }),
    },
    providers: {
      ...bridge.providers,
      list: async () => instances,
      accountStatus: async (id: string) => ({ success: true as const, status: statuses[id] ?? { signedIn: false } }),
    },
  };
  (window as unknown as { draggy: unknown }).draggy = fake;
}

const EMPTY: MetricSummary = { unit: "day", firstAt: null, recordedSince: null, chats: 0, groups: [] };

const previousModels = () => [...CLOUD, ...LOCAL].map((model) => ({ ...model, perDay: model.perDay * 0.95 }));

function StatisticsPreview() {
  const [now] = useState(() => Date.now());
  const list = states(now);
  const [state, setState] = useState(() => {
    const asked = new URLSearchParams(window.location.search).get("stats");
    return asked && list[asked] ? asked : "month";
  });
  const [installed, setInstalled] = useState<string | null>(null);
  if (installed !== state) {
    install(list[state], now);
    setInstalled(state);
  }
  const lang = new URLSearchParams(window.location.search).get("lang") ?? "en";
  setUiLanguage(lang);
  const t = (key: string) => translations[lang]?.[key] || translations.en[key] || key;
  return (
    <div className="space-y-4">
      <SegmentedControl size="dense" ariaLabel="State" value={state} onChange={setState} options={Object.entries(list).map(([id, entry]) => ({ value: id, label: entry.label }))} />
      <div className="max-w-[720px]" data-stats-preview={state}>
        {installed === state && <StatisticsTab key={state} t={t} onNewChat={() => {}} />}
      </div>
    </div>
  );
}

/** The preview on a page of its own: light or dark by `&theme=`, language by `&lang=`, text size in px by `&size=`. */
export function StatisticsPage() {
  const query = new URLSearchParams(window.location.search);
  const dark = query.get("theme") === "dark";
  document.body.classList.toggle("dark", dark);
  document.documentElement.style.setProperty("font-size", rootFontSize(Number(query.get("size") ?? 13)));
  return (
    <div data-theme={dark ? "dark" : "light"} className={`${dark ? "dark " : ""}min-h-screen bg-surface-canvas p-8 text-text-primary`}>
      <StatisticsPreview />
    </div>
  );
}
