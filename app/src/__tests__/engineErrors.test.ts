import fs from "node:fs";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { engineFailure, engineUnreachable, errorPage } from "../ai/engineErrors";
import { classifyTurnError, isTransient } from "../agent/turnHistory";
import { failureOf } from "../ai/llamaStream";
import { languages, translations } from "../translations";

function speak(language: string) {
  vi.stubGlobal("document", { documentElement: { lang: language } });
}

afterEach(() => vi.unstubAllGlobals());

describe("engineFailure", () => {
  it("explains the failures Draggy's logs have shown, and points at the article on each", () => {
    const image = engineFailure("image input is not supported - hint: you may need to provide the mmproj");
    expect(image).toContain("cannot read images");
    expect(image).toContain("https://docs.draggy.org/error#image-not-supported");

    expect(engineFailure('Failed to parse messages: Missing tool call type: {"function":{}}')).toContain(
      "/error#tool-call-unreadable",
    );
    expect(engineFailure("E gguf_init_from_file: failed to open GGUF file 'x-00002-of-00004.gguf'")).toContain(
      "/error#missing-model-file",
    );
  });

  it("explains a full context, a busy engine and a missing memory", () => {
    expect(engineFailure("the request exceeds the available context size")).toContain("/error#context-too-long");
    expect(engineFailure("Loading model")).toContain("/error#model-still-loading");
    expect(engineFailure("cudaMalloc failed: out of memory")).toContain("/error#out-of-memory");
  });

  it("is a link in chat, where markdown is rendered, and a bare address elsewhere", () => {
    expect(engineFailure("Loading model", { markdown: true })).toMatch(
      /\[More about this error\]\(https:\/\/docs\.draggy\.org\/error#model-still-loading\)$/,
    );
    expect(engineFailure("Loading model")).toMatch(/ https:\/\/docs\.draggy\.org\/error#model-still-loading$/);
  });

  it("keeps the engine's own words when it cannot explain them, so there is something to search for", () => {
    const said = engineFailure("something nobody has seen");
    expect(said).toContain("reported a problem: something nobody has seen");
    expect(said).toContain("/error#unknown-engine-error");
  });

  it("says so when the engine gave no reason at all", () => {
    expect(engineFailure("")).toContain("/error#engine-would-not-start");
    expect(engineFailure(undefined)).toContain("/error#engine-would-not-start");
  });

  it("does not mistake a failed load for a model that is merely loading", () => {
    const failed = engineFailure("E llama_model_load: error loading model: something unheard of");
    expect(failed).not.toContain("still loading");
    expect(failed).toContain("/error#unknown-engine-error");
  });

  it("explains each way colibri can fail to load a model", () => {
    const kinds = {
      "colibri-nomem": /needs more memory/,
      "colibri-io": /could not read/,
      "colibri-format": /not in a format/,
      "colibri-unsupported": /cannot run/,
      "colibri-blocked": /Windows blocked/,
    };
    for (const [kind, pattern] of Object.entries(kinds)) {
      const text = engineFailure({ error: "x", kind, params: { model: "Qwen3-Coder" } });
      expect(text).toMatch(pattern);
      expect(text).toContain("/error#colibri-");
    }
  });

  it("words every kind a provider can fail with", () => {
    const source = fs.readFileSync(path.resolve(__dirname, "../../../core/crates/providers/src/types.rs"), "utf8");
    const block = source.slice(source.indexOf("pub enum ErrorKind"));
    const kinds = [...block.slice(0, block.indexOf("}")).matchAll(/rename = "([^"]+)"/g)].map((match) => match[1]);
    expect(kinds.length).toBeGreaterThan(10);
    for (const kind of kinds) expect(engineFailure({ error: "x", kind }), kind).not.toContain("unknown-engine-error");
  });

  it("uses what the main process says about its own failures, not its English", () => {
    const slow = engineFailure({ error: "x", kind: "load-timeout", params: { model: "big.gguf" } });
    expect(slow).toContain("big.gguf took too long to load");
    expect(slow).toContain("/error#load-timeout");

    const parts = engineFailure({ error: "x", kind: "parts-missing", params: { model: "big-00001-of-00003.gguf", parts: "big-00002-of-00003.gguf" } });
    expect(parts).toContain("big-00002-of-00003.gguf");
    expect(parts).toContain("/error#model-parts-missing");

    expect(engineFailure({ error: "x", kind: "another-model" })).toContain("/error#another-model-started");
    expect(engineFailure({ error: "x", kind: "engine-missing" })).toContain("/error#engine-would-not-start");
    const taken = engineFailure({ error: "x", kind: "port-in-use", params: { model: "m.gguf" } });
    expect(taken).toContain("Another program is using the port");
    expect(taken).toContain("/error#port-in-use");
  });

  it("explains a crash by its last words when they are a known cause, and by the crash when they are not", () => {
    const memory = engineFailure({
      kind: "stopped-loading",
      params: { model: "big.gguf", code: "1", reason: "cudaMalloc failed: out of memory" },
    });
    expect(memory).toContain("/error#out-of-memory");

    // The engine's last two lines are always its own wrapper; the cause is earlier in the output.
    const buried = engineFailure({
      kind: "stopped-loading",
      params: {
        model: "new.gguf",
        code: "1",
        reason: "srv load_model: failed to load model srv llama_server: exiting due to model loading error",
        log: "E llama_model_load: error loading model: unknown model architecture: 'newthing'\nE srv load_model: failed to load model",
      },
    });
    expect(buried).toContain("/error#unsupported-architecture");

    // A tokenizer newer than the engine is an old engine, not a corrupt file.
    const tokenizer = engineFailure({
      kind: "stopped-loading",
      params: {
        model: "Qwen4-35B-A3B-UD-Q4_K_M-00001-of-00002.gguf",
        code: "1",
        reason: "srv load_model: failed to load model",
        log: "E llama_model_load: error loading model: error loading model vocabulary: unknown pre-tokenizer type: 'qwen4'\nE srv load_model: failed to load model",
      },
    });
    expect(tokenizer).toContain("/error#unsupported-architecture");

    const unknown = engineFailure({
      kind: "stopped-loading",
      params: { model: "big.gguf", code: "3", reason: "something nobody has seen" },
    });
    expect(unknown).toContain("big.gguf (exit code 3): something nobody has seen");
    expect(unknown).toContain("/error#engine-stopped-loading");
  });

  it("shows a failure whose kind it has no message for in the provider's own words", () => {
    const said = engineFailure({ kind: "provider-something-new", error: "Your key has expired" });
    expect(said).toContain("Your key has expired");
    expect(said).toContain("/error#unknown-engine-error");
  });

  it("has a message for an engine that cannot be reached", () => {
    expect(engineUnreachable()).toContain("could not reach");
    expect(engineUnreachable()).toContain("/error#engine-unreachable");
  });
});

describe("a provider's failure", () => {
  it("names the provider by its label, with the article for the kind", () => {
    const said = engineFailure(failureOf({ kind: "provider-invalid-key", status: 401, provider: "Anthropic (API key)", providerMessage: "invalid x-api-key" }), { markdown: true });
    expect(said).toContain("Anthropic (API key) did not accept the API key");
    expect(said).toContain("(https://docs.draggy.org/error#provider-invalid-key)");
    expect(said).not.toContain("invalid x-api-key");
  });

  it("keeps the provider's own words when the kind says nothing more", () => {
    const said = engineFailure(failureOf({ kind: "provider-unknown-error", provider: "Groq", providerMessage: "upstream fell over" }));
    expect(said).toContain("Groq reported a problem: upstream fell over");
    expect(said).toContain("/error#provider-unknown-error");
  });

  it("says where to turn off Tools for a model the server will not give tools", () => {
    const said = engineFailure(failureOf({ kind: "provider-tools-unsupported", status: 400, provider: "My vLLM", providerMessage: "tools param requires --jinja flag" }));
    expect(said).toContain("turn off Tools for it in Settings → Providers, in My vLLM's list of models");
    expect(said).toContain("tools param requires --jinja flag");
    expect(said).toContain("/error#provider-tools-unsupported");
  });

  it("says which levels go with tools, not to turn the tools off", () => {
    const said = engineFailure(failureOf({ kind: "provider-tools-or-thinking", status: 400, provider: "OpenAI", providerMessage: "Function tools with reasoning_effort are not supported" }));
    expect(said).toContain("Set thinking to Off or Auto, or choose another model");
    expect(said).toContain("Function tools with reasoning_effort are not supported");
    expect(said).not.toContain("turn off Tools");
  });

  it("says that a silent provider was given up, and does not send the message again by itself", () => {
    const said = engineFailure(failureOf({ kind: "provider-silent", message: "Nothing arrived for 600 seconds.", provider: "OpenRouter" }));
    expect(said).toContain("OpenRouter sent nothing for a long time");
    expect(said).toContain("/error#provider-silent");
    for (const language of ["en", "fr", "es", "ru"]) {
      speak(language);
      expect(isTransient(classifyTurnError(engineFailure(failureOf({ kind: "provider-silent" }))))).toBe(false);
    }
  });

  it("says who when no instance was named, in the reader's language", () => {
    expect(engineFailure(failureOf({ kind: "provider-unreachable" }))).toContain("The provider could not be reached");
    speak("fr");
    expect(engineFailure(failureOf({ kind: "provider-no-credit", provider: "OpenAI" }))).toContain("OpenAI indique que le compte n'a plus de crédit");
  });
});

describe("an account's failure", () => {
  afterEach(() => vi.useRealTimers());

  it("says the account is signed out, or its runtime would not start, with the article on each", () => {
    const out = engineFailure(failureOf({ kind: "account-signed-out", provider: "ChatGPT" }));
    expect(out).toContain("ChatGPT is signed out. Sign in again in Settings, under Providers.");
    expect(out).toContain("/error#account-signed-out");
    expect(engineFailure(failureOf({ kind: "account-runtime-unavailable", provider: "ChatGPT" }))).toContain("/error#account-runtime-unavailable");
  });


  it("gives a spent plan's reset in the reader's clock, with the day only when it is not today", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 8, 28, 9, 0));
    const later = new Date(2026, 8, 28, 14, 30);
    const said = engineFailure(failureOf({ kind: "account-limit-reached", provider: "ChatGPT", resetsAt: later.getTime() / 1000 }));
    const time = new Intl.DateTimeFormat("en", { hour: "numeric", minute: "2-digit" }).format(later);
    expect(said).toContain(`ChatGPT has used up the plan's allowance until ${time}.`);
    expect(said).toContain("/error#account-limit-reached");

    const monday = new Date(2026, 8, 28 + 2, 8, 0);
    const day = new Intl.DateTimeFormat("en", { weekday: "long", hour: "numeric", minute: "2-digit" }).format(monday);
    expect(engineFailure(failureOf({ kind: "account-limit-reached", provider: "ChatGPT", resetsAt: monday.getTime() / 1000 }))).toContain(`until ${day}.`);
  });

  it("does not invent a reset the runtime did not give", () => {
    const said = engineFailure(failureOf({ kind: "account-limit-reached", provider: "ChatGPT" }));
    expect(said).toContain("ChatGPT has used up the plan's allowance for now.");
    expect(said).not.toContain("until");
  });
});

describe("in another language", () => {
  it("answers in the reader's language and links to the article in it", () => {
    speak("fr");

    const said = engineFailure("Loading model", { markdown: true });
    expect(said).toContain("Le modèle est encore en cours de chargement");
    expect(said).toContain("[En savoir plus sur cette erreur](https://docs.draggy.org/fr/error#model-still-loading)");
  });

  it("falls back to English, and to the English article, for a language the site does not have", () => {
    speak("xx");

    expect(engineFailure("Loading model")).toContain("The model is still loading");
    expect(errorPage("xx")).toBe("https://docs.draggy.org/error");
  });

  it("gives English the address without a language folder, as the site does", () => {
    expect(errorPage("en")).toBe("https://docs.draggy.org/error");
    expect(errorPage("es")).toBe("https://docs.draggy.org/es/error");
  });
});

describe("the messages in every language", () => {
  const keys = Object.keys(translations.en).filter((key) => /^(engine|provider|account)[A-Z]/.test(key));
  const placeholders = (text: string) => [...text.matchAll(/\{(\w+)\}/g)].map((match) => match[1]).sort();

  it("finds the engine messages to check", () => {
    expect(keys.length).toBeGreaterThanOrEqual(17);
  });

  for (const { code } of languages) {
    it(`${code} keeps the placeholders English has, so a name or a reason is never lost`, () => {
      const wrong = keys.filter(
        (key) => placeholders(translations[code][key]).join() !== placeholders(translations.en[key]).join(),
      );
      expect(wrong).toEqual([]);
    });

    it(`${code} never shows the engine's jargon in a message`, () => {
      // "llama." and "llama-" are the engine's names; "llamada" is Spanish for a call.
      const jargon = keys.filter((key) => /gguf|mmproj|llama[.-]/i.test(translations[code][key]));
      expect(jargon).toEqual([]);
    });
  }
});

describe("a model start that could not install the missing engine", () => {
  const causes = {
    unreachable: /could not download/,
    refused: /answered with an error/,
    "rate-limited": /within an hour/,
    checksum: /checksum/,
    "no-release": /a day old/,
    other: /could not install/,
  };

  it("says what happened and that Draggy tries again at the next start", () => {
    for (const [cause, says] of Object.entries(causes)) {
      const message = engineFailure({ error: "x", kind: "engine-missing", params: { cause } });
      expect(message, cause).toMatch(says);
      expect(message, cause).toContain("the next time you start a local model");
      expect(message, cause).toContain("/error#engine-would-not-start");
    }
  });

  it("never tells anyone to reinstall Draggy, in any language", () => {
    const keys = [
      "missingGgufEngine",
      "engineDownloadUnreachable",
      "engineDownloadRefused",
      "engineDownloadRateLimited",
      "engineDownloadChecksum",
      "engineDownloadNoRelease",
    ];
    for (const language of Object.keys(translations)) {
      for (const key of keys) {
        const text = translations[language][key];
        expect(text, `${language} ${key}`).toBeTruthy();
        expect(text, `${language} ${key}`).not.toMatch(/reinstal|réinstall|переустанов|offline|hors ligne|sin conexión|офлайн/i);
      }
    }
  });
});
