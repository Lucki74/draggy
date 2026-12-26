import { readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { storageProblemText } from "../app/useSessions";
import { BACKEND_ERRORS, backendError } from "../backendErrors";
import { setUiLanguage, uiText } from "../i18n";
import { translations } from "../translations";

const RUST = [path.resolve(__dirname, "../../src-tauri/src"), path.resolve(__dirname, "../../../core/crates")];

/** Every Rust file of the app and of core, so a sentence that moves to another file is still found. */
function rustSource(): string {
  return RUST.flatMap((folder) =>
    readdirSync(folder, { recursive: true, encoding: "utf8" })
      .filter((name) => name.endsWith(".rs"))
      .map((name) => readFileSync(path.join(folder, name), "utf8")),
  ).join("\n");
}

afterEach(() => setUiLanguage("en"));

describe("backend errors in the user's language", () => {
  it("knows only sentences the backend really says", () => {
    const rust = rustSource();
    const gone = Object.keys(BACKEND_ERRORS).filter((sentence) => !rust.includes(JSON.stringify(sentence)));
    expect(gone).toEqual([]);
  });

  it("translates each one, with every slot of the sentence filled", () => {
    for (const language of ["fr", "es", "ru"]) {
      setUiLanguage(language);
      for (const [sentence, key] of Object.entries(BACKEND_ERRORS)) {
        const said = sentence.replace(/\{\w*\}/g, "42");
        const shown = backendError(said);
        expect(shown, `${language} ${key}`).toBe(translations[language][key].replace(/\{\w+\}/g, "42"));
        expect(shown, `${language} ${key}`).not.toBe(said);
        expect(shown.includes("42"), `${language} ${key}`).toBe(said.includes("42"));
      }
    }
  });

  it("translates the reason inside a sentence too", () => {
    setUiLanguage("fr");
    expect(backendError("Embedding stopped: The embedding model nomic is not downloaded.")).toBe(
      "L'indexation s'est arrêtée : Le modèle d'embedding nomic n'est pas téléchargé.",
    );
  });

  it("translates the reason a chat could not be deleted", () => {
    setUiLanguage("fr");
    const problem = { key: "chatNotDeleted", values: { reason: "The chat database is not open." } } as const;
    expect(storageProblemText(problem, uiText)).toContain(translations.fr.backendDatabaseClosed);
  });

  it("does not take another missing thing for a missing file", () => {
    setUiLanguage("fr");
    expect(backendError("There is no notes.md.")).toBe("notes.md n'existe pas.");
    expect(backendError("There is no skill called \"notes\".")).toBe("Il n'y a pas de skill nommé « notes ».");
  });

  it("takes a rejected call, and leaves what it does not know in the backend's words", () => {
    setUiLanguage("es");
    expect(backendError(new Error("Git is not installed."))).toBe("Git no está instalado.");
    expect(backendError("fatal: bad object HEAD")).toBe("fatal: bad object HEAD");
    expect(backendError(undefined)).toBe("");
  });
});
