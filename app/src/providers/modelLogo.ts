/** Each logo in ./icons and the words that name its models or their maker. A starred word also counts inside a longer
 * one ("codeqwen", "deepseekv3"); the others stand alone, so "phi" never finds "dolphin". */
const FAMILIES: Record<string, string> = {
  claude: "claude* anthropic",
  openai: "gpt gptoss chatgpt* openai codex",
  gemma: "gemma*",
  gemini: "gemini* google palm",
  meta: "llama llamav llamaguard codellama tinyllama meta",
  mistral: "mistral* mixtral* ministral codestral devstral magistral pixtral voxtral mathstral leanstral",
  qwen: "qwen* qwq qvq alibaba tongyi",
  deepseek: "deepseek*",
  xai: "grok xai x-ai",
  zai: "glm chatglm codegeex zai z-ai zhipu zhipuai thudm",
  moonshot: "kimi* moonshot*",
  minimax: "minimax* abab",
  microsoft: "phi wizardlm microsoft",
  nvidia: "nemotron* nvidia",
  cohere: "cohere* c4ai commandr",
  nousresearch: "hermes* nous nousresearch",
  ibm: "granite ibm",
  perplexity: "sonar perplexity",
  baidu: "ernie baidu",
  hunyuan: "hunyuan* tencent",
  doubao: "doubao* bytedance",
  stepfun: "stepfun",
  xiaomimimo: "mimo xiaomi xiaomimimo",
  yi: "yi 01-ai",
  tii: "falcon tii tiiuae",
  ai2: "olmo olmoe molmo tulu allenai ai2",
  liquid: "lfm liquid liquidai",
  ai21: "jamba ai21 ai21labs",
  internlm: "internlm* internvl* intern",
  rwkv: "rwkv",
  upstage: "solar upstage",
  lg: "exaone lg lgai",
  arcee: "arcee",
  reka: "reka rekaai",
  baichuan: "baichuan*",
  openchat: "openchat",
  stability: "stablelm stablecode stability stabilityai",
  huggingface: "smollm smolvlm zephyr",
  llava: "llava*",
};

/** Words too common to trust anywhere but at the start of a name. */
const OPENINGS: [RegExp, string][] = [
  [/^(opus|sonnet|haiku|fable)(?![a-z])/, "claude"],
  [/^o[1-9](?![a-z0-9])/, "openai"],
  [/^(command|aya)(?![a-z])/, "cohere"],
  [/^step-?[1-9](?!\d)/, "stepfun"],
  [/^seed-/, "doubao"],
  [/^stable-/, "stability"],
];

/** Not OpenAI's GPT and not Claude's Opus, though the names begin alike. */
const LOOKALIKES = /\bgpt-?(4all|neo[a-z]*|j)(?![a-z0-9])|^opus-mt(?![a-z])/g;

/** A first match that yields to a later one. Meta's licence puts "Llama" first in the name of whatever is built on it,
 * and Google's two families share a maker ("google_gemma-3"). */
const YIELDS: Record<string, string[]> = { meta: ["nvidia", "perplexity", "ai2"], gemini: ["gemma"] };

const WORDS = new Map<string, string>();
const STEMS: [string, string][] = [];
for (const [logo, words] of Object.entries(FAMILIES)) {
  for (const word of words.split(" ")) {
    if (word.endsWith("*")) STEMS.push([word.slice(0, -1), logo]);
    else WORDS.set(word, logo);
  }
}

function logoOfWord(word: string): string | undefined {
  const letters = /^[a-z]*/.exec(word)?.[0] ?? "";
  return WORDS.get(word) ?? WORDS.get(letters) ?? STEMS.find(([stem]) => word.includes(stem))?.[1];
}

function firstLogo(text: string): string | undefined {
  let first: string | undefined;
  for (const word of text.split(/[^a-z0-9]+/)) {
    const logo = logoOfWord(word);
    if (!logo) continue;
    if (first && YIELDS[first].includes(logo)) return logo;
    first ??= logo;
    if (!YIELDS[first]) return first;
  }
  return first;
}

function findLogo(id: string): string | undefined {
  const path = id.toLowerCase().replace(/^@[^/]*\//, "").split("/");
  const name = (path.pop() ?? "").replace(LOOKALIKES, "");
  const owner = path.pop() ?? "";
  return OPENINGS.find(([opening]) => opening.test(name))?.[1] ?? firstLogo(name) ?? WORDS.get(owner) ?? firstLogo(owner);
}

const known = new Map<string, string | undefined>();

/** The logo of the family named first in a model's id, file name or provider reference, else of its owner ("x-ai/").
 * Undefined when neither says, so the caller shows the provider's. */
export function modelLogo(id: string): string | undefined {
  if (!known.has(id)) known.set(id, findLogo(id));
  return known.get(id);
}

/** Catalog ids whose logo file is named after the brand rather than the id. */
const BRAND: Record<string, string> = {
  chatgpt: "openai",
  anthropic: "claude",
  "ollama-cloud": "ollama",
};

/** The logo file of a provider type; a brand is its own. */
export const logoFile = (type: string) => BRAND[type] ?? type;
