import { hueFor } from "../utils";
import { logoFile } from "./modelLogo";

// A few projects publish their logo only as a bitmap.
const FILES = import.meta.glob<string>("./icons/*.{svg,png}", { eager: true, query: "?url", import: "default" });
const url = (name: string) => FILES[`./icons/${name}.svg`] ?? FILES[`./icons/${name}.png`];

/** One-colour logos: painted with the text colour so they stay visible in both themes. */
const MONO = new Set([
  "openai", "xai", "groq", "cerebras", "openrouter", "moonshot", "zai", "ollama", "lmstudio", "nebius", "custom",
  "ibm", "liquid", "ai21", "reka", "nousresearch", "xiaomimimo", "yi",
]);

/** Logos drawn on a hard square: rounded to match the tiles beside them. */
const TILE = new Set(["localai", "textgen"]);

/** Logos in a dark ink, painted lighter on a dark ground. */
const DARK_INK = new Set(["baidu", "fireworks", "rwkv", "siliconflow", "tii"]);

/** A provider's logo, or its first letter on a tile when it has none (the server types without a brand mark). */
export function ProviderIcon({ type, name, size = "w-5 h-5" }: { type: string | undefined; name: string; size?: string }) {
  const file = type ? logoFile(type) : "";
  const src = file ? url(file) : undefined;
  const box = `${size} flex-shrink-0 select-none`;

  if (src && MONO.has(file)) {
    return (
      <span
        aria-hidden="true"
        data-icon={file}
        className={`${box} inline-block align-middle bg-text-primary`}
        style={{
          maskImage: `url("${src}")`,
          maskSize: "contain",
          maskRepeat: "no-repeat",
          maskPosition: "center",
          WebkitMaskImage: `url("${src}")`,
          WebkitMaskSize: "contain",
          WebkitMaskRepeat: "no-repeat",
          WebkitMaskPosition: "center",
        }}
      />
    );
  }
  if (src) return <img src={src} alt="" aria-hidden="true" data-icon={file} className={`${box} align-middle object-contain${TILE.has(file) ? " rounded-md" : ""}${DARK_INK.has(file) ? " dark-ink" : ""}`} />;

  return (
    <span
      aria-hidden="true"
      className={`${box} rounded-md flex items-center justify-center text-[0.625rem] font-medium text-white`}
      style={{ backgroundColor: `hsl(${hueFor(name)} 55% 45%)` }}
    >
      {name.slice(0, 1).toUpperCase()}
    </span>
  );
}
