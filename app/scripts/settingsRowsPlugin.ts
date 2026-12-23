import path from "node:path";
import type { Plugin } from "vite";
import { readSettingsRows } from "./settingsRows.ts";

const ID = "virtual:settings-rows";

/** Serves the settings read from the pages' source, so the search index is made anew with every
 * build, test run and hot reload and cannot fall behind the pages. */
export function settingsRows(): Plugin {
  const entryFile = path.resolve(import.meta.dirname, "../src/settings/SettingsPage.tsx");
  let read: string[] = [];
  return {
    name: "settings-rows",
    resolveId: (id) => (id === ID ? `\0${ID}` : undefined),
    load(id) {
      if (id !== `\0${ID}`) return;
      const { entries, files, unreadable } = readSettingsRows(entryFile);
      read = files;
      for (const file of files) this.addWatchFile(file);
      for (const place of unreadable) this.warn(`${place}: settings search cannot read this setting's name. Write it as t("key").`);
      return `export default ${JSON.stringify(entries)};`;
    },
    hotUpdate({ file, modules }) {
      if (!read.includes(path.normalize(file))) return;
      const index = this.environment.moduleGraph.getModuleById(`\0${ID}`);
      return index ? [...modules, index] : undefined;
    },
  };
}
