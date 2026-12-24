import type { Routing, RoutingMode, RoutingRules, RoutingSort, ServiceTier } from "../types";

/** The only provider that takes routing rules. */
export const ROUTED_PROVIDER = "openrouter";

export const MODES: RoutingMode[] = ["flex", "balanced", "nitro", "exacto", "custom"];
export const PRECISIONS = ["int4", "int8", "fp4", "fp8", "fp16", "bf16", "fp32"];

/** What an account that set nothing has. Mirrors `Routing::default` in core/crates/providers. */
export const NEUTRAL: Routing = {
  mode: "balanced",
  serviceTier: "standard",
  sort: "automatic",
  hostRule: "any",
  hosts: [],
  allowFallbacks: true,
  requireParameters: false,
  quantizations: [],
  zdr: false,
  allowTraining: true,
  distillable: false,
};

/** The tier and order each mode stands for, shown under it and kept when the user moves on to Custom. */
const PRESETS: Record<Exclude<RoutingMode, "custom">, { serviceTier: ServiceTier; sort: RoutingSort }> = {
  flex: { serviceTier: "flex", sort: "price" },
  balanced: { serviceTier: "standard", sort: "automatic" },
  nitro: { serviceTier: "priority", sort: "throughput" },
  exacto: { serviceTier: "standard", sort: "exacto" },
};

const SUFFIXES: Partial<Record<RoutingMode, string>> = { flex: "floor", nitro: "nitro", exacto: "exacto" };
const SORTING_VARIANTS = ["nitro", "floor", "exacto"];

/** The model's own rules, or the defaults when it has none. */
export function rulesFor(rules: RoutingRules | undefined, model: string | null): Routing {
  return (model !== null && rules?.models?.[model]) || rules?.defaults || NEUTRAL;
}

export function orderOf(routing: Routing): { serviceTier: ServiceTier; sort: RoutingSort } {
  return routing.mode === "custom" ? { serviceTier: routing.serviceTier, sort: routing.sort } : PRESETS[routing.mode];
}

export function withMode(routing: Routing, mode: RoutingMode): Routing {
  return { ...routing, ...(mode === "custom" ? orderOf(routing) : {}), mode };
}

/** The rules with one set replaced: the model's own, or the defaults when no model is named. */
export function withRouting(rules: RoutingRules | undefined, model: string | null, routing: Routing): RoutingRules {
  const base = rules ?? { defaults: NEUTRAL };
  return model === null ? { ...base, defaults: routing } : { ...base, models: { ...base.models, [model]: routing } };
}

/** The rules with a model back on the defaults. */
export function withoutModel(rules: RoutingRules, model: string): RoutingRules {
  const models = { ...rules.models };
  delete models[model];
  return { ...rules, models };
}

/** The part of a chat request these rules decide. Mirrors `Routing::apply` in core/crates/providers. */
export function sentFor(rules: RoutingRules | undefined, model: string): Record<string, unknown> {
  const routing = rulesFor(rules, model);
  const pinned = model.split(":").slice(1).some((variant) => SORTING_VARIANTS.includes(variant));
  const custom = routing.mode === "custom";
  const suffix = custom ? (routing.sort === "exacto" ? "exacto" : undefined) : SUFFIXES[routing.mode];
  const provider: Record<string, unknown> = {};

  if (custom && !pinned && routing.sort !== "automatic" && routing.sort !== "exacto") provider.sort = routing.sort;
  const maxPrice = {
    ...(routing.maxPriceIn !== undefined && { prompt: routing.maxPriceIn }),
    ...(routing.maxPriceOut !== undefined && { completion: routing.maxPriceOut }),
  };
  if (Object.keys(maxPrice).length > 0) provider.max_price = maxPrice;
  if (routing.minThroughput !== undefined) provider.preferred_min_throughput = routing.minThroughput;
  if (routing.maxLatency !== undefined) provider.preferred_max_latency = routing.maxLatency;
  if (routing.hostRule !== "any" && routing.hosts.length > 0) provider[routing.hostRule] = routing.hosts;
  if (!routing.allowFallbacks) provider.allow_fallbacks = false;
  if (routing.requireParameters) provider.require_parameters = true;
  if (routing.quantizations.length > 0) provider.quantizations = routing.quantizations;
  if (routing.zdr) provider.zdr = true;
  if (!routing.allowTraining) provider.data_collection = "deny";
  if (routing.distillable) provider.enforce_distillable_text = true;

  return {
    model: suffix && !pinned ? `${model}:${suffix}` : model,
    ...(custom && routing.serviceTier !== "standard" && { service_tier: routing.serviceTier }),
    ...(Object.keys(provider).length > 0 && { provider }),
  };
}
