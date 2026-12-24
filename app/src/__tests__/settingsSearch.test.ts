import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";
import entries from "virtual:settings-rows";
import { readSettingsRows } from "../../scripts/settingsRows";
import { translate } from "../i18n";
import { SETTINGS_GROUPS } from "../settings/pages";
import { markMatches, searchSettings, type SettingResult } from "../settings/search";
import { SEARCH_WORDS } from "../settings/searchWords";
import { BLIND_QUERIES, SETTINGS_QUERIES, type SettingsQuery } from "./helpers/settingsQueries";

const pages = SETTINGS_GROUPS.flatMap((group) => group.pages);
const ids = (results: SettingResult[]) => results.map((result) => result.id);
const first = (query: string, language = "en") => searchSettings(query, language)[0]?.id;

function placeOf({ query, language, page, setting }: SettingsQuery): number {
  const isPage = pages.some((one) => one.id === page && one.label === setting);
  return searchSettings(query, language).findIndex(
    (result) => (!page || result.page === page) && (isPage ? result.isPage : result.id.endsWith(`/${setting}`)),
  );
}

function measure(queries: SettingsQuery[]) {
  const places = queries.map((query) => ({ query, place: placeOf(query) }));
  return {
    first: places.filter(({ place }) => place === 0).length,
    firstThree: places.filter(({ place }) => place >= 0 && place < 3).length,
    missed: places.filter(({ place }) => place < 0 || place > 2).map(({ query }) => `${query.language}: ${query.query}`),
  };
}

describe("what people type", () => {
  it("leaves out filler words written with accents", () => {
    expect(ids(searchSettings("настройка голоса", "ru"))).toEqual(ids(searchSettings("голоса", "ru")));
  });

  it("gives no two settings of one page the same name", () => {
    for (const language of ["en", "fr", "es", "ru"]) {
      const named = [...new Set(entries.filter((entry) => entry.kind === "row").map((entry) => `${entry.page}/${entry.label}`))];
      const shown = named.map((id) => `${id.split("/")[0]}/${translate(language, id.split("/")[1] as never)}`);
      expect(shown.filter((name, at) => shown.indexOf(name) !== at), language).toEqual([]);
    }
  });

  it("finds every setting of the author's table in the first three, and nearly all of them first", () => {
    const { first: top, missed } = measure(SETTINGS_QUERIES);
    expect(SETTINGS_QUERIES.length).toBeGreaterThanOrEqual(60);
    expect(missed).toEqual([]);
    expect(top).toBeGreaterThanOrEqual(107);
  });

  it("does as well on queries written without seeing its words", () => {
    const { first: top, firstThree, missed } = measure(BLIND_QUERIES);
    expect(missed).toEqual(["en: stop it from saving stuff about me"]);
    expect(top).toBeGreaterThanOrEqual(73);
    expect(firstThree).toBeGreaterThanOrEqual(79);
  });
});

describe("matching", () => {
  it("takes words in any order, unfinished, misspelled, unaccented and in capitals", () => {
    for (const query of ["text size", "size text", "tex siz", "TEXT SIZE", "txet size", "textsize"]) expect(first(query), query).toBe("general/textSize");
    expect(first("generation d'images", "fr")).toBe("models/capabilityImageGeneration");
  });

  it("finds English names while the app is in another language", () => {
    for (const language of ["fr", "es", "ru"]) expect(first("context window", language)).toBe("models/fixedContextSize");
  });

  it("puts a page before the settings on it when its name is typed", () => {
    expect(searchSettings("memory", "en")[0]).toMatchObject({ page: "memory", isPage: true });
    expect(ids(searchSettings("memory", "en"))).toContain("memory/memoryEnabled");
  });

  it("finds nothing for nonsense, blanks and punctuation", () => {
    for (const query of ["", "   ", "?!", "zzqx blorf"]) expect(searchSettings(query, "en")).toEqual([]);
  });

  it("says where a setting is and why it matched", () => {
    const [theme] = searchSettings("dark mode", "en");
    expect(theme).toMatchObject({ name: "Theme", place: ["App", "General", "Appearance"] });
    expect(theme.note).toContain("dark mode");
  });

  it("marks what was typed in the text as it is written, accents and all", () => {
    expect(markMatches("Clé d'API", "cle")).toEqual([
      { text: "Clé", hit: true },
      { text: " d'API", hit: false },
    ]);
    expect(markMatches("Text size", "siz").filter((part) => part.hit)).toEqual([{ text: "siz", hit: true }]);
  });
});

describe("the list of settings", () => {
  it("covers every page in the menu and no other", () => {
    const read = entries.filter((entry) => entry.kind === "page").map((entry) => entry.page);
    expect([...read].sort()).toEqual(pages.map((page) => page.id).sort());
  });

  it("can read the name of every row", () => {
    expect(readSettingsRows(path.resolve(import.meta.dirname, "../settings/SettingsPage.tsx")).unreadable).toEqual([]);
  });

  it("has no everyday words left over from a setting that is gone", () => {
    const names = new Set([...entries.map((entry) => entry.label), ...pages.map((page) => page.label)]);
    expect(Object.keys(SEARCH_WORDS).filter((key) => !names.has(key))).toEqual([]);
  });

  it("follows a new page however its parts are written, and reports a name it cannot read", () => {
    const folder = mkdtempSync(path.join(tmpdir(), "settings-rows-"));
    const write = (name: string, text: string) => {
      mkdirSync(path.dirname(path.join(folder, name)), { recursive: true });
      writeFileSync(path.join(folder, name), text);
    };
    try {
      write("SettingsPage.tsx", `import NewPage from "./new"; export default () => <div>{tab === "new" && <NewPage t={t} />}</div>;`);
      write("new/index.tsx", `import { Part } from "./parts"; export default ({ t }) => <Page><Part /><Row label={on ? t("theme") : t("language")} /></Page>;`);
      write("new/parts/index.ts", `export { Inner as Part } from "./Inner";`);
      write("new/parts/Inner.tsx", `export const Inner = memo(function Inner() { return <Row label={t("textSize")} />; });`);
      const read = readSettingsRows(path.join(folder, "SettingsPage.tsx"));
      expect(read.entries.map((entry) => entry.label)).toEqual([undefined, "textSize", "theme", "language"]);
      expect(read.unreadable).toEqual([]);

      write("new/parts/Inner.tsx", `export const Inner = () => <Row label={t(names[index])} />;`);
      expect(readSettingsRows(path.join(folder, "SettingsPage.tsx")).unreadable).toEqual([`${path.join(folder, "new/parts/Inner.tsx")}:1`]);
    } finally {
      rmSync(folder, { recursive: true });
    }
  });
});
