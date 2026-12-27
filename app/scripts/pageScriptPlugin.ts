import path from "node:path";
import { build, type Plugin } from "vite";

const QUERY = "?page";
/** The name its exports have inside the script. */
export const PAGE_SCRIPT_NAME = "draggyPage";

/** Shaders are text, which no minifier makes smaller. Their comments and indents go here. */
const plainShaders = (): Plugin => ({
  name: "plain-shaders",
  enforce: "pre",
  transform: (code, id) => (id.endsWith("/shaders.ts") ? code.replace(/\/\*[^]*?\*\/|[ \t]*\/\/.*$|^[ \t]+/gm, "") : undefined),
});

/** `import text from "./entry.ts?page"` gives the entry and all it imports as the text of one script, for a page the app
 * shows in a frame. */
export function pageScript(): Plugin {
  const parts = new Map<string, string[]>();
  return {
    name: "page-script",
    enforce: "pre",
    async resolveId(id, importer) {
      if (!id.endsWith(QUERY)) return;
      const entry = await this.resolve(id.slice(0, -QUERY.length), importer, { skipSelf: true });
      return entry && `\0${entry.id}${QUERY}`;
    },
    async load(id) {
      if (!id.startsWith("\0") || !id.endsWith(QUERY)) return;
      const entry = id.slice(1, -QUERY.length);
      const made = await build({
        configFile: false,
        logLevel: "warn",
        publicDir: false,
        plugins: [plainShaders()],
        build: { write: false, minify: true, lib: { entry, formats: ["iife"], name: PAGE_SCRIPT_NAME } },
      });
      const [bundle] = Array.isArray(made) ? made : [made];
      if (!("output" in bundle)) throw new Error(`No script came of ${entry}.`);
      const [{ code, moduleIds }] = bundle.output;
      // It stands in the page between script tags.
      if (/<\/?script|<!--/i.test(code)) this.error(`${entry} holds text that would end its script.`);
      parts.set(id, moduleIds.map((part) => path.normalize(part)));
      for (const part of moduleIds) this.addWatchFile(part);
      return `export default ${JSON.stringify(code)};`;
    },
    hotUpdate({ file, modules }) {
      const touched = [...parts].filter(([, files]) => files.includes(path.normalize(file))).map(([id]) => this.environment.moduleGraph.getModuleById(id));
      const found = touched.filter((module) => module !== undefined);
      return found.length ? [...modules, ...found] : undefined;
    },
  };
}
