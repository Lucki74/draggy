import { afterEach, describe, expect, it } from "vitest";
import { refusalText } from "../chat/attachmentRefusal";
import { MAX_IMAGE_BYTES, MAX_TEXT_FILE_BYTES, planAttachment } from "../chat/attachments";
import { setUiLanguage } from "../i18n";
import { translations } from "../translations";

/** What a person reads when a file is not taken. */
function refused(name: string, size: number, { language = "en", type = "", visionSupported = true } = {}): string {
  setUiLanguage(language);
  const file = { name, size, type };
  const plan = planAttachment(file, { visionSupported });
  if (plan.kind !== "reject") throw new Error(`${name} was taken`);
  // Intl puts a non-breaking space before the unit in some languages.
  return refusalText(file, plan.reason, { visionSupported }, (key) => translations[language][key]).replace(/[\u00a0\u202f]/g, " ");
}

afterEach(() => setUiLanguage("en"));

describe("a file that is too large", () => {
  it.each([
    ["server.log", 3_200_000, "server.log is 3.2 MB, but a text file can be at most 1 MB."],
    ["thesis.pdf", 48_000_000, "thesis.pdf is 48 MB, but a document can be at most 25 MB."],
    ["beach.jpg", 24_500_000, "beach.jpg is 24.5 MB, but a picture can be at most 20 MB."],
    ["wedding.mov", 6_100_000_000, "wedding.mov is 6.1 GB, but a video can be at most 4 GB."],
  ])("names %s, its size and the limit for its kind", (name, size, sentence) => {
    expect(refused(name, size)).toBe(sentence);
  });

  it("never reads as exactly the limit when it is just over", () => {
    expect(refused("notes.txt", MAX_TEXT_FILE_BYTES + 1)).toBe("notes.txt is 1.1 MB, but a text file can be at most 1 MB.");
    expect(refused("photo.png", MAX_IMAGE_BYTES + 1)).toContain("is 21 MB, but a picture can be at most 20 MB");
  });

  it("holds an SVG to the text limit when the model reads it as text", () => {
    expect(refused("map.svg", 30_000_000, { visionSupported: false })).toContain("a text file can be at most 1 MB");
  });

  it.each([
    ["fr", "a.log fait 3,2 Mo, mais un fichier texte ne peut pas dépasser 1 Mo."],
    ["es", "a.log ocupa 3,2 MB, pero un archivo de texto puede ocupar como máximo 1 MB."],
    ["ru", "a.log занимает 3,2 МБ, а текстовый файл может занимать не больше 1 МБ."],
  ])("is said in %s with that language's numbers and units", (language, sentence) => {
    expect(refused("a.log", 3_200_000, { language })).toBe(sentence);
  });
});

describe("a file of a kind Draggy can't read", () => {
  it.each([
    ["letter.doc", ".docx"],
    ["letter.odt", ".docx"],
    ["Budget.XLS", ".xlsx"],
    ["talk.ppt", ".pptx"],
  ])("%s: says to save it as %s", (name, wanted) => {
    const sentence = refused(name, 1000);
    expect(sentence).toContain(`save ${name} as ${wanted} and attach that`);
  });

  it("says only that the kind isn't supported when there is nothing to save it as", () => {
    // A name from outside must not reach the methods every object has.
    for (const name of ["archive.zip", "odd.constructor"]) {
      const said = refusalText({ name, size: 1000, type: "" }, "unsupportedFile", { visionSupported: true }, (key) => translations.en[key]);
      expect(said).toBe(`${name} - unsupported file type`);
    }
  });
});
