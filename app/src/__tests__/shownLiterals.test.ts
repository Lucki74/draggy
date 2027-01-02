import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { translations } from "../translations";

/** English literals in the shapes failure text takes must have a key, or be listed with the reason
 * they never reach the screen. English built any other way is not seen. */

const SOURCE_DIR = path.resolve(__dirname, "..");
const SHAPES =
  /(?:\b(?:new\s+\w*)?Error\(\s*|\berror:\s*|\.(?:message|error)\s*(?:\|\||\?\?)\s*)("(?:[^"\\\n]|\\.)*"|`(?:[^`\\]|\\.)*`|'(?:[^'\\\n]|\\.)*')/g;

const NOT_SHOWN: { file: string; reason: string; literals: string[] }[] = [
  { file: "agent/coreTaskManager.ts", reason: "the fold's answer to Rust, which shows only that the fold failed", literals: ['"fold failed"'] },
  { file: "storage.ts", reason: "damaged settings, which are only logged and read again", literals: ['"the stored settings are damaged"'] },
  { file: "agent/taskManager.ts", reason: "an AbortError, which is never shown", literals: ['"aborted"'] },
  { file: "agent/smart.ts", reason: "a missing risk model, which only turns into an approval card", literals: ['"missing"'] },
  {
    file: "agent/riskModel.ts",
    reason: "a failed rating, which only turns into an approval card",
    literals: ['"The risk model is not available"', '"The risk model could not rate this command"'],
  },
  {
    file: "api/answer.ts",
    reason: "the local API's answer to the program that called it",
    literals: ['"No model is selected in Draggy yet."', '"The request was cancelled."'],
  },
  { file: "api/useApiBridge.ts", reason: "the local API's answer", literals: ['"No model is selected in Draggy yet."'] },
  { file: "app/AppShell.tsx", reason: "logged; the compare page lets the user try again", literals: ['"the chat could not be read"'] },
  { file: "app/browserDriver.ts", reason: "a failure kind; the settings row shows its own key for it", literals: ['"failed"'] },
  { file: "app/useSessions.ts", reason: "logged", literals: ['"not saved"'] },
  { file: "media/copyPicture.ts", reason: "logged", literals: ['"no png"'] },
  {
    file: "chat/mermaid.ts",
    reason: "PNG export; the screen shows mermaidActionFailed",
    literals: ['"no canvas"', '"render failed"', '"too large, save SVG"'],
  },
  { file: "chat/RewindDialog.tsx", reason: "logged; the screen shows the check failure", literals: ['"checkpoint status unavailable"'] },
  { file: "chat/transcriptExport.ts", reason: "inside the exported transcript, which is English throughout", literals: ['"unknown error"'] },
  { file: "chat/sendablePicture.ts", reason: "caught; the screen shows unreadableImage", literals: ['"Could not read file"', '"no canvas"'] },
  {
    file: "chat/widget.ts",
    reason: "the answer to a widget's call, not the screen",
    literals: [
      '"A widget may only call its own server."',
      '"A widget may only call tools that read."',
      '"The Permissions settings of Draggy block this call."',
      '"That server is not running."',
    ],
  },
  {
    file: "images/imageJob.ts",
    reason: "the code picks the shown text: E_CANCELLED shows nothing, E_ENGINE_MISSING is mapped",
    literals: ['"Cancelled"', '"The image engine is not available in this build."'],
  },
  {
    file: "images/pullImageModel.ts",
    reason: "the desktop app always has the bridge; a failed download shows as a phase",
    literals: ['"Downloading a model requires the desktop app."', '"The download failed"'],
  },
  { file: "llama.ts", reason: "the desktop app always has the bridge", literals: ['"Downloading a model requires the desktop app."'] },
  { file: "speechWorker.ts", reason: "a file name and an HTTP status, no words", literals: ["`${file}: HTTP ${response.status}`"] },
  {
    file: "tools/github.ts",
    reason: "the tool's result, which the model reads",
    literals: ["`TOOL ERROR (${name}): ${NO_BRIDGE}`"],
  },
  {
    file: "storage.ts",
    reason: "logged",
    literals: ["`${due.length - imported} of ${due.length} chats were not written`", '"no result"'],
  },
  { file: "tools/builtin.ts", reason: "tool results for the model", literals: ['"the index is unavailable"'] },
  { file: "tools/webTools.ts", reason: "a tool result for the model", literals: ['"No data"'] },
  { file: "tools/git.ts", reason: "a tool result for the model", literals: ['"unknown error"'] },
  { file: "tools/mcp.ts", reason: "tool results for the model", literals: ['"unknown error"'] },
  { file: "tools/memory.ts", reason: "a tool result for the model", literals: ['"Use action add with a title and text, or replace and remove with an id."'] },
  {
    file: "remote/host.ts",
    reason: "a code the paired device turns into a sentence",
    literals: ['"failed"'],
  },
  { file: "remote/ui/RemoteApp.tsx", reason: "a code that is turned into a sentence", literals: ['"not_found"'] },
  { file: "remote/ui/noSpeech.ts", reason: "a mistake in the code, as nothing on that page records", literals: ['"Speech recognition runs on the PC."'] },
  { file: "remote/ui/photo.ts", reason: "a photo that cannot be read shows the general failure", literals: ['"no canvas"'] },
  { file: "remote/ui/remoteContext.ts", reason: "a mistake in the code, which no user can cause", literals: ['"useRemoteTools needs RemoteContext"'] },
  {
    file: "tools/tasks.ts",
    reason: "tool results for the model",
    literals: [
      '"Nothing could be typed into that task."',
      '"That task could not be read."',
      '"That task could not be stopped."',
      '"That task could not be waited for."',
    ],
  },
  { file: "ui/gallery/ComponentGallery.tsx", reason: "sample text in the developer gallery", literals: ['"Erreur"', '"Error"'] },
  {
    file: "ui/gallery/ImagePreview.tsx",
    reason: "sample text in the developer gallery",
    literals: [
      '"There is not enough memory for this image model: it needs about 9 GB. Close the chat model or pick a smaller image model. [More about this error](https://example.invalid/error)"',
    ],
  },
  { file: "ui/gallery/SettingsPreview.tsx", reason: "sample text in the developer gallery", literals: ['"Server returned HTTP 404"'] },
  { file: "voice/cloudVoice.ts", reason: "the desktop app always has the bridge", literals: ['"Cloud voices need the desktop app."'] },
  {
    file: "voice/denoise.ts",
    reason: "logged; the microphone works without the denoiser",
    literals: ['"RNNoise could not allocate its state"', '"Unexpected RNNoise build"'],
  },
];

function sourceFiles(dir: string, collected: string[] = []): string[] {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === "__tests__" || entry.name === "node_modules") continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) sourceFiles(full, collected);
    else if (/\.tsx?$/.test(entry.name) && !entry.name.endsWith(".d.ts")) collected.push(full);
  }
  return collected;
}

function englishLiterals(): Set<string> {
  const found = new Set<string>();
  for (const file of sourceFiles(SOURCE_DIR)) {
    const source = fs.readFileSync(file, "utf8");
    const name = path.relative(SOURCE_DIR, file).replaceAll("\\", "/");
    for (const match of source.matchAll(SHAPES)) {
      const text = match[1].slice(1, -1);
      if (text in translations.en) continue;
      if (/[A-Za-z]/.test(text.replace(/\$\{[^}]*\}/g, ""))) found.add(`${name} ${match[1]}`);
    }
  }
  return found;
}

describe("failure text Draggy writes itself", () => {
  const found = englishLiterals();
  const listed = new Set(NOT_SHOWN.flatMap((entry) => entry.literals.map((literal) => `${entry.file} ${literal}`)));

  it("has no English literal that is not listed as never shown", () => {
    const unlisted = [...found].filter((hit) => !listed.has(hit));
    expect(unlisted, "give these a translation key, or list them with the reason they are never shown").toEqual([]);
  });

  it("lists no literal that is gone", () => {
    expect([...listed].filter((entry) => !found.has(entry))).toEqual([]);
  });
});
