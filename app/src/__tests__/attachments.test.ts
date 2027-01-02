import { describe, expect, it } from "vitest";
import {
  ACCEPTED_EXTENSIONS,
  DOCUMENT_EXTENSIONS,
  IMAGE_EXTENSIONS,
  MAX_DOCUMENT_BYTES,
  MAX_IMAGE_BYTES,
  MAX_TEXT_FILE_BYTES,
  MAX_SOUND_BYTES,
  MAX_VIDEO_BYTES,
  extensionOf,
  looksLikeImage,
  looksLikeVideo,
  planAttachment,
} from "../chat/attachments";
import {
  SLASH_COMMANDS,
  clampSlashIndex,
  matchSlashCommands,
  slashQueryFor,
} from "../chat/slashCommands";

const file = (name: string, size = 100, type = "") => ({ name, size, type });
const seeing = { visionSupported: true };
const blind = { visionSupported: false };

describe("extensionOf", () => {
  it("reads the extension", () => {
    expect(extensionOf("report.docx")).toBe("docx");
  });

  it("lower-cases it, because Windows does not", () => {
    expect(extensionOf("REPORT.DOCX")).toBe("docx");
  });

  it("takes the last one", () => {
    expect(extensionOf("archive.tar.gz")).toBe("gz");
  });

  it("has nothing to read from a name with no dot", () => {
    expect(extensionOf("Makefile")).toBe("");
  });

  it("treats a dotfile as having no extension", () => {
    expect(extensionOf(".gitignore")).toBe("gitignore");
  });
});

describe("looksLikeImage", () => {
  it("believes the MIME type", () => {
    expect(looksLikeImage(file("photo", 10, "image/png"))).toBe(true);
  });

  it("falls back to the extension when there is no type", () => {
    expect(looksLikeImage(file("photo.jpg"))).toBe(true);
  });

  it("says no to a document", () => {
    expect(looksLikeImage(file("report.docx"))).toBe(false);
  });
});

describe("planning what to do with a dropped file", () => {
  it("accepts an image when the model can see", () => {
    expect(planAttachment(file("photo.png", 1000), seeing)).toEqual({
      kind: "image",
      extension: "png",
    });
  });

  it("keeps an image for a model that sees when this one cannot", () => {
    expect(planAttachment(file("photo.png", 1000), blind)).toEqual({ kind: "image", extension: "png" });
  });

  it("refuses an image that is too large", () => {
    expect(planAttachment(file("photo.png", MAX_IMAGE_BYTES + 1), seeing)).toEqual({
      kind: "reject",
      reason: "fileTooLarge",
    });
  });

  it("accepts all major image formats when the model can see", () => {
    for (const ext of ["png", "jpg", "jpeg", "webp", "gif", "ico", "avif", "tiff", "bmp"]) {
      expect(planAttachment(file(`image.${ext}`, 1000), seeing)).toEqual({
        kind: "image",
        extension: ext,
      });
    }
  });

  it("falls back to text for SVG when model cannot see", () => {
    expect(planAttachment(file("icon.svg", 500), blind)).toEqual({
      kind: "text",
      extension: "svg",
    });
  });

  it("accepts an image exactly at the limit", () => {
    expect(planAttachment(file("photo.png", MAX_IMAGE_BYTES), seeing).kind).toBe("image");
  });

  it("routes every office format and PDF to the document reader", () => {
    for (const extension of DOCUMENT_EXTENSIONS) {
      expect(planAttachment(file(`a.${extension}`), seeing).kind, extension).toBe(
        "document",
      );
    }
  });

  it("gives documents their own larger limit", () => {
    expect(planAttachment(file("a.pdf", MAX_TEXT_FILE_BYTES + 1), seeing).kind).toBe(
      "document",
    );
    expect(planAttachment(file("a.pdf", MAX_DOCUMENT_BYTES + 1), seeing)).toEqual({
      kind: "reject",
      reason: "fileTooLarge",
    });
  });

  it("accepts source code and plain text", () => {
    expect(planAttachment(file("main.ts"), seeing).kind).toBe("text");
    expect(planAttachment(file("notes.md"), seeing).kind).toBe("text");
    expect(planAttachment(file("data.csv"), seeing).kind).toBe("text");
  });

  it("holds text files to the smallest limit", () => {
    expect(planAttachment(file("big.log", MAX_TEXT_FILE_BYTES + 1), seeing)).toEqual({
      kind: "reject",
      reason: "fileTooLarge",
    });
  });

  it("leaves a format it does not know to its contents, whatever its size", () => {
    for (const name of ["Dockerfile", "Makefile", "LICENSE", "main.tf", "user.proto", "film.srt", "archive.zip"]) {
      expect(planAttachment(file(name), seeing).kind, name).toBe("text");
      expect(planAttachment(file(name, MAX_TEXT_FILE_BYTES + 1), seeing).kind, name).toBe("text");
    }
  });

  it("refuses an office format another program can save better", () => {
    for (const name of ["letter.rtf", "letter.doc", "table.ods"]) {
      expect(planAttachment(file(name), seeing), name).toEqual({ kind: "reject", reason: "unsupportedFile" });
    }
  });

  it("judges by extension regardless of case", () => {
    expect(planAttachment(file("REPORT.PDF"), seeing).kind).toBe("document");
  });

  it("prefers the document reader over the text reader for a .pdf", () => {
    // Both lists could plausibly claim it; the order of the checks decides,
    // and reading a PDF as text produces bytes rather than words.
    expect(planAttachment(file("a.pdf"), seeing).kind).toBe("document");
  });

  it("treats a MIME-typed image without an extension as an image", () => {
    expect(planAttachment(file("clipboard", 10, "image/png"), seeing).kind).toBe("image");
  });

  it("offers documents and text in the picker, but not images", () => {
    // Images are added separately, and only when the model can see.
    for (const extension of DOCUMENT_EXTENSIONS) {
      expect(ACCEPTED_EXTENSIONS).toContain(extension);
    }
    for (const extension of IMAGE_EXTENSIONS) {
      expect(ACCEPTED_EXTENSIONS).not.toContain(extension);
    }
  });
});

describe("slash commands", () => {
  it("opens on a slash, with every command one side or the other offers", () => {
    expect(slashQueryFor("/")).toBe("");

    const chat = matchSlashCommands("/", { surface: "chat" });
    const code = matchSlashCommands("/", { surface: "code" });
    const offered = new Set([...chat, ...code].map((command) => command.id));

    expect(offered.size).toBe(SLASH_COMMANDS.length);
  });

  it("keeps the code commands out of Chat", () => {
    const chat = matchSlashCommands("/", { surface: "chat" }).map((command) => command.id);

    for (const id of ["memory", "init", "permissions"]) {
      expect(chat).not.toContain(id);
    }
    expect(chat).toContain("new");
    expect(chat).toContain("web");
  });

  it("offers them in Code", () => {
    const code = matchSlashCommands("/", { surface: "code" }).map((command) => command.id);

    for (const id of ["memory", "init", "permissions", "new"]) {
      expect(code).toContain(id);
    }
  });

  it("narrows to a code command as it is typed", () => {
    expect(matchSlashCommands("/mem", { surface: "code" }).map((c) => c.id)).toEqual([
      "memory",
    ]);
    expect(matchSlashCommands("/mem")).toEqual([]);
  });

  it("narrows as the command is typed", () => {
    expect(matchSlashCommands("/se").map((c) => c.id)).toEqual(["settings"]);
  });

  it("ignores case", () => {
    expect(matchSlashCommands("/SET").map((c) => c.id)).toEqual(["settings"]);
  });

  it("closes as soon as there is a space", () => {
    // "/dev/null is not a file" is a sentence. Leaving the menu open would
    // make Enter run a command instead of sending the message.
    expect(slashQueryFor("/new thing")).toBeNull();
    expect(matchSlashCommands("/new thing")).toEqual([]);
  });

  it("stays closed for text that does not start with a slash", () => {
    expect(slashQueryFor("what is 2+2")).toBeNull();
    expect(slashQueryFor("")).toBeNull();
    expect(slashQueryFor("a/b")).toBeNull();
  });

  it("matches nothing for a command that does not exist", () => {
    expect(matchSlashCommands("/zzz")).toEqual([]);
  });

  it("gives every command a unique id and a label to translate", () => {
    const ids = SLASH_COMMANDS.map((command) => command.id);
    expect(new Set(ids).size).toBe(ids.length);
    for (const command of SLASH_COMMANDS) expect(command.label).toBeTruthy();
  });
});

describe("keeping the highlighted command in range", () => {
  it("leaves a valid index alone", () => {
    expect(clampSlashIndex(2, 5)).toBe(2);
  });

  it("pulls an index back as the list shrinks under it", () => {
    expect(clampSlashIndex(7, 3)).toBe(2);
  });

  it("never goes negative", () => {
    expect(clampSlashIndex(-1, 3)).toBe(0);
    expect(clampSlashIndex(4, 0)).toBe(0);
  });
});

describe("video attachments", () => {
  it("recognises a video by its extension", () => {
    expect(planAttachment(file("clip.mp4", 1000), seeing)).toEqual({
      kind: "video",
      extension: "mp4",
    });
    expect(planAttachment(file("clip.MOV", 1000), seeing)).toEqual({
      kind: "video",
      extension: "mov",
    });
  });

  it("recognises a video by its MIME type", () => {
    expect(looksLikeVideo(file("recording", 100, "video/webm"))).toBe(true);
  });

  it("refuses a video over the cap", () => {
    expect(planAttachment(file("big.mp4", MAX_VIDEO_BYTES + 1), seeing)).toEqual({
      kind: "reject",
      reason: "fileTooLarge",
    });
    expect(planAttachment(file("big.mp4", MAX_VIDEO_BYTES), seeing).kind).toBe("video");
  });

  it("reads .ts as TypeScript unless the type says transport stream", () => {
    expect(planAttachment(file("index.ts"), seeing).kind).toBe("text");
    expect(planAttachment(file("capture.ts", 100, "video/mp2t"), seeing)).toEqual({
      kind: "video",
      extension: "ts",
    });
  });

  it("accepts a video when the model cannot see", () => {
    expect(planAttachment(file("clip.mp4", 1000), blind)).toEqual({
      kind: "video",
      extension: "mp4",
    });
  });
});

describe("sound attachments", () => {
  it("recognises a recording by its extension or its MIME type, whatever the model can do", () => {
    expect(planAttachment(file("memo.M4A", 100), blind)).toEqual({ kind: "sound", extension: "m4a" });
    expect(planAttachment(file("memo", 100, "audio/ogg"), blind).kind).toBe("sound");
  });

  it("refuses one over the cap", () => {
    expect(planAttachment(file("long.mp3", MAX_SOUND_BYTES + 1), blind)).toEqual({ kind: "reject", reason: "fileTooLarge" });
  });
});
