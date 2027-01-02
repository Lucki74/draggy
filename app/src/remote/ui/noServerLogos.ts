/** Stands in for `providers/logos` in this bundle. The computer names models here and never the server they come from,
 * so the logos of servers stay out: a few of them weigh more than all the others together. */
const ALL = import.meta.glob<string>(
  [
    "../../providers/icons/*.{svg,png}",
    "!../../providers/icons/{cerebras,custom,fireworks,gpt4all,groq,jan,koboldcpp,lemonade,llamacpp,lmstudio,localai,nebius,ollama,openrouter,sambanova,sglang,siliconflow,textgen,together}.*",
  ],
  { eager: true, query: "?url", import: "default" },
);

export const LOGOS: Record<string, string> = Object.fromEntries(Object.entries(ALL).map(([path, url]) => [`./icons/${path.split("/").at(-1)}`, url]));
