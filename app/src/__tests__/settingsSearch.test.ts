import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";
import entries from "virtual:settings-rows";
import { readSettingsRows } from "../../scripts/settingsRows";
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
  it("finds every setting of the author's table in the first three, and nearly all of them first", () => {
    const { first: top, missed } = measure(SETTINGS_QUERIES);
    expect(SETTINGS_QUERIES.length).toBeGreaterThanOrEqual(60);
    expect(missed).toEqual([]);
    expect(top).toBeGreaterThanOrEqual(79);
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
  it("covers every page, and every page finds itself by name", () => {
    for (const page of pages) expect(entries.some((entry) => entry.page === page.id && entry.kind === "page"), page.id).toBe(true);
  });

  it("has no everyday words left over from a setting that is gone", () => {
    const names = new Set([...entries.map((entry) => entry.label), ...pages.map((page) => page.label)]);
    expect(Object.keys(SEARCH_WORDS).filter((key) => !names.has(key))).toEqual([]);
  });

  it("gives everyday words in all four languages", () => {
    for (const [key, words] of Object.entries(SEARCH_WORDS)) for (const text of words) expect(text.trim(), key).not.toBe("");
  });

  it("refuses a row whose name it cannot read, instead of leaving it out", () => {
    const folder = mkdtempSync(path.join(tmpdir(), "settings-rows-"));
    const page = (label: string) => `export default () => <div>{tab === "new" && <Row label={${label}} />}</div>;`;
    const file = path.join(folder, "SettingsPage.tsx");
    try {
      writeFileSync(file, page('t("textSize")'));
      expect(readSettingsRows(file).entries.map((entry) => entry.label)).toEqual([undefined, "textSize"]);
      writeFileSync(file.replace("Page", "Other"), page("t(names[index])"));
      expect(() => readSettingsRows(file.replace("Page", "Other"))).toThrow(/cannot read this setting's name/);
    } finally {
      rmSync(folder, { recursive: true });
    }
  });
});
