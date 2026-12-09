/** Name patterns and the logo file each one points to, checked in order. */
const PATTERNS: [RegExp, string][] = [
  [/claude|anthropic|opus|sonnet|haiku|fable/, "claude"],
  [/gpt|openai|\bo[1-9]\b|o[1-9]-|codex|chatgpt/, "openai"],
  [/gemma/, "gemma"],
  [/gemini|google|palm/, "gemini"],
  [/llava/, "llava"],
  [/llama|^meta/, "meta"],
  [/mistral|mixtral|codestral|ministral|devstral|magistral|pixtral/, "mistral"],
  [/qwen|qwq|alibaba/, "qwen"],
  [/deepseek/, "deepseek"],
  [/grok|x-ai|xai/, "xai"],
  [/glm|z-ai|zai|zhipu/, "zai"],
  [/kimi|moonshot/, "moonshot"],
  [/minimax/, "minimax"],
  [/phi-?\d|microsoft|wizardlm/, "microsoft"],
  [/nemotron|nvidia/, "nvidia"],
  [/command-|cohere|\baya/, "cohere"],
  [/hermes|nous/, "nousresearch"],
  [/granite|ibm/, "ibm"],
  [/sonar|perplexity/, "perplexity"],
  [/ernie|baidu/, "baidu"],
  [/hunyuan|tencent/, "hunyuan"],
  [/doubao|bytedance|seed-/, "doubao"],
  [/step-?\d|stepfun/, "stepfun"],
  [/mimo|xiaomi/, "xiaomimimo"],
  [/^yi-|01-ai/, "yi"],
  [/falcon|^tii/, "tii"],
  [/olmo|allenai|ai2/, "ai2"],
  [/lfm|liquid/, "liquid"],
  [/jamba|ai21/, "ai21"],
  [/internlm|intern/, "internlm"],
  [/rwkv/, "rwkv"],
  [/solar|upstage/, "upstage"],
  [/exaone|^lg/, "lg"],
  [/arcee/, "arcee"],
  [/reka/, "reka"],
  [/baichuan/, "baichuan"],
  [/openchat/, "openchat"],
  [/stable|stability/, "stability"],
];

/** The logo that fits a model, from its vendor prefix ("x-ai/grok-4") or its name ("Qwen3-8B.gguf"). */
export function modelVendor(id: string): string | undefined {
  const text = id.toLowerCase().replace(/^~/, "");
  const slash = text.indexOf("/");
  const owner = slash > 0 ? text.slice(0, slash) : "";
  const name = slash > 0 ? text.slice(slash + 1) : text;
  for (const part of [owner, name]) {
    if (!part) continue;
    const hit = PATTERNS.find(([pattern]) => pattern.test(part));
    if (hit) return hit[1];
  }
  return undefined;
}
