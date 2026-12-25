// The recorded clips and screenshots a page or wiki article shows.

import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";
import { escapeAttr } from "./markup.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");

/** Sizes of the screenshots, written by tools/images.mjs, so every <img> carries a width and a height. */
const shots = JSON.parse(readFileSync(join(root, "assets", "img", "shots.json"), "utf8"));

/**
 * A recorded clip: a muted looping video with a pause button and an expand button. The clips are recorded from the real app by scripts/clips.cjs in the
 * app repo; each has an mp4, a webm and a poster in assets/clips and a .json beside them.
 */
/** The take recorded in this language when there is one (<name>-<code>-<tone>), else the English one. */
function localized(dir, name, tone, ext, code) {
  const own = `${dir}/${name}-${code}-${tone}.${ext}`;
  return code && code !== "en" && existsSync(join(root, own)) ? own : `${dir}/${name}-${tone}.${ext}`;
}

export function clip(t, to, name, altKey, code) {
  const label = t(altKey).replace(/"/g, "&quot;");
  // Light and dark takes: assets/clips/<name>-<tone>.{webm,mp4,jpg}. CSS shows the one that matches
  // the system theme, so the hidden one never loads (preload="none").
  const file = (tone, ext) => to.asset(localized("assets/clips", name, tone, ext, code));
  // The poster never ships in the HTML: a display: none video still fetches it. site.js sets it from
  // data-poster for the take on show, when the clip nears the viewport. The hero, which is always
  // on screen, paints its poster as an inline background instead, so it also shows without JS.
  const first = name === "hero";
  const video = (tone) => `<video class="only-${tone}" muted playsinline loop preload="none" data-poster="${file(tone, "jpg")}"${first ? ` style="background:url(${file(tone, "jpg")}) center / cover"` : ""} aria-label="${label}" width="1280" height="800">
                  <source src="${file(tone, "webm")}" type="video/webm" />
                  <source src="${file(tone, "mp4")}" type="video/mp4" />
                </video>`;
  return `<figure class="clip" data-clip="${name}">
              <div class="app-frame clip-frame">
                ${video("light")}
                ${video("dark")}
                <div class="clip-controls">
                  <button class="clip-toggle" type="button" aria-label="${escapeAttr(t("clip.play"))}" data-pause="${escapeAttr(t("clip.pause"))}" data-play="${escapeAttr(t("clip.play"))}">
                    <svg class="icon" aria-hidden="true"><use href="#i-pause" /></svg>
                  </button>
                  <button class="clip-expand" type="button" aria-label="${escapeAttr(t("clip.expand"))}">
                    <svg class="icon" aria-hidden="true"><use href="#i-arrows-out" /></svg>
                  </button>
                </div>
              </div>
            </figure>`;
}
/**
 * A screenshot in both palettes, as AVIF and WebP. The first source that matches wins, so the dark
 * ones come first and only apply under prefers-color-scheme: dark. site.js rewrites the media of the
 * dark ones (data-tone="dark") when the visitor picks a theme. The PNG is what an old browser gets.
 */
export function picture(t, to, name, altKey, loading, code) {
  const size = shots[name];
  if (!size) throw new Error(`{{shot:${name}}}: not in assets/img/shots.json, run npm run images`);

  // A shot with a "-phone" crop, the same size, gets it first under a width query: a phone
  // reads the closer picture and anything wider the whole window.
  const files = shots[`${name}-phone`] ? [`${name}-phone`, name] : [name];
  const src = (tone, ext, file = name) => to.asset(localized("assets/img", file, tone, ext, code));
  const source = (file, tone, ext) => {
    const width = file === name ? "" : "(max-width: 600px)";
    const dark = tone === "dark" ? "(prefers-color-scheme: dark)" : "";
    const media = [width, dark].filter(Boolean).join(" and ");
    return `<source type="image/${ext}" data-tone="${tone}"${width ? ` data-width="${width}"` : ""} srcset="${src(tone, ext, file)}"${
      media ? ` media="${media}"` : ""
    } />`;
  };
  const alt = escapeAttr(t(altKey));
  const hint = loading === "eager" ? 'fetchpriority="high"' : 'loading="lazy" decoding="async"';

  return `<picture data-shot="${name}">
                ${files
                  .flatMap((file) => ["dark", "light"].flatMap((tone) => ["avif", "webp"].map((ext) => source(file, tone, ext))))
                  .join("\n                ")}
                <img class="shot" src="${src("light", "png")}" width="${size.width}" height="${size.height}" alt="${alt}" ${hint} />
              </picture>`;
}
