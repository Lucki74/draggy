/** Which model family a model's name belongs to, for its icon. The value is a logo file in providers/icons. */

/** Each logo and the words that name its models. A word matches the start of a part of the name, so "qwen" finds
 * "qwen3.6-27b" but "phi" never finds "dolphin". */
export const FAMILIES: [string, string[]][] = [
  ["qwen", ["qwen", "qwq", "qvq"]],
  ["nvidia", ["nvidia", "nemotron"]],
  ["openai", ["gpt", "chatgpt", "openai"]],
  ["meta", ["llama", "codellama", "meta"]],
  ["gemma", ["gemma", "codegemma", "paligemma", "medgemma"]],
  ["gemini", ["gemini"]],
  ["mistral", ["mistral", "mixtral", "ministral", "codestral", "devstral", "magistral", "pixtral", "voxtral"]],
  ["deepseek", ["deepseek"]],
  ["microsoft", ["phi", "wizardlm", "microsoft"]],
  ["claude", ["claude"]],
  ["xai", ["grok"]],
  ["cohere", ["command", "aya", "cohere"]],
  ["yi", ["yi"]],
  ["zai", ["glm", "chatglm", "codegeex"]],
  ["baichuan", ["baichuan"]],
  ["internlm", ["internlm", "internvl"]],
  ["minimax", ["minimax", "abab"]],
  ["moonshot", ["kimi", "moonshot"]],
  ["hunyuan", ["hunyuan"]],
  ["doubao", ["doubao"]],
  ["stepfun", ["stepfun", "step1", "step2", "step3"]],
  ["tii", ["falcon"]],
  ["ibm", ["granite"]],
  ["huggingface", ["smollm", "smolvlm", "zephyr"]],
  ["liquid", ["lfm"]],
  ["baidu", ["ernie"]],
  ["openchat", ["openchat"]],
  ["stability", ["stablelm", "stablecode"]],
  ["ai21", ["jamba"]],
  ["reka", ["reka"]],
  ["upstage", ["solar"]],
  ["perplexity", ["sonar"]],
  ["arcee", ["arcee"]],
  ["rwkv", ["rwkv"]],
  ["llava", ["llava"]],
  ["ai2", ["olmo", "olmoe", "molmo", "tulu"]],
  ["nousresearch", ["hermes", "nous"]],
  ["lg", ["exaone"]],
  ["xiaomimimo", ["mimo"]],
];

const BY_WORD = new Map(FAMILIES.flatMap(([logo, words]) => words.map((word) => [word, logo] as const)));
const WORDS = [...BY_WORD.keys()].sort((a, b) => b.length - a.length);

/** The logo of the family named first in the model's name, so "deepseek-r1-distill-qwen" is DeepSeek's. */
export function familyOf(name: string): string | null {
  const parts = name.toLowerCase().split(/[^a-z0-9]+/).filter(Boolean);
  for (const part of parts) {
    const word = WORDS.find((candidate) => part.startsWith(candidate));
    if (word) return BY_WORD.get(word) ?? null;
  }
  return null;
}

/** The organization of a Hugging Face repo id such as "Qwen/Qwen3.6-27B". */
export function orgOf(repo: string | null | undefined): string | null {
  const org = repo?.split("/")[0]?.trim();
  return org && repo?.includes("/") ? org : null;
}
