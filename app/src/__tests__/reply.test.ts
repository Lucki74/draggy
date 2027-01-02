import { afterEach, describe, expect, it, vi } from "vitest";
import {
  streamVoiceChat,
  createThinkFilter,
  generateReply,
  isMarker,
  markerPending,
  searchQuery,
  summariseResults,
} from "../voice/reply";
import { VOICE_FIRST_WORD_MS, VOICE_MAX_CHARS, VOICE_MAX_WRITTEN_CHARS } from "../voice/constants";

afterEach(() => {
  vi.unstubAllGlobals();
});

function chatStream(deltas: string[]) {
  const encoder = new TextEncoder();
  const events = [
    ...deltas.map(
      (content) =>
        `data: ${JSON.stringify({ choices: [{ index: 0, delta: { content }, finish_reason: null }] })}\n\n`,
    ),
    `data: ${JSON.stringify({ choices: [{ index: 0, delta: {}, finish_reason: "stop" }] })}\n\n`,
    "data: [DONE]\n\n",
  ];
  let index = 0;

  return new ReadableStream<Uint8Array>({
    pull(controller) {
      if (index >= events.length) {
        controller.close();
        return;
      }
      controller.enqueue(encoder.encode(events[index++]));
    },
  });
}

/** Each call answers with the next scripted stream of deltas. */
function installChat(passes: string[][]) {
  const bodies: Record<string, unknown>[] = [];
  let pass = 0;

  vi.stubGlobal(
    "fetch",
    vi.fn(async (_url: string, init?: RequestInit) => {
      bodies.push(JSON.parse(String(init?.body)));
      return new Response(chatStream(passes[pass++] ?? []), { status: 200 });
    }),
  );

  return bodies;
}

function run(
  passes: string[][],
  options: {
    searchEnabled?: boolean;
    search?: (query: string) => Promise<string>;
  } = {},
) {
  const bodies = installChat(passes);
  const spoken: string[] = [];
  const searched: string[] = [];

  const result = generateReply(
    {
      model: "talker",
      system: "be brief",
      turns: [{ role: "user", content: "hello" }],
      searchEnabled: options.searchEnabled ?? true,
      signal: new AbortController().signal,
      search: options.search ?? (async () => ""),
    },
    {
      onSpeech: (piece) => spoken.push(piece),
      onSearch: (query) => searched.push(query),
    },
  );

  return { result, spoken, searched, bodies };
}

describe("holding back an opening that could be a search request", () => {
  it("waits while the text is still a prefix of the marker", () => {
    expect(markerPending("")).toBe(true);
    expect(markerPending("S")).toBe(true);
    expect(markerPending("SEA")).toBe(true);
    expect(markerPending("search")).toBe(true);
  });

  it("releases as soon as it cannot be the marker", () => {
    expect(markerPending("Sea otters")).toBe(false);
    expect(markerPending("It's")).toBe(false);
    expect(markerPending("Yes.")).toBe(false);
  });

  it("releases once the probe is longer than the marker either way", () => {
    expect(markerPending("SEARCH:")).toBe(false);
    expect(markerPending("Searching")).toBe(false);
  });

  it("recognises the marker however it is spaced", () => {
    expect(isMarker("SEARCH: berlin weather")).toBe(true);
    expect(isMarker("Search : berlin")).toBe(true);
    expect(isMarker("Searching the web")).toBe(false);
  });

  it("reads the keywords off the line", () => {
    expect(searchQuery("SEARCH: berlin weather today")).toBe("berlin weather today");
    expect(searchQuery("SEARCH: berlin\nand more")).toBe("berlin");
    expect(searchQuery("SEARCH:")).toBeNull();
    expect(searchQuery("It's about four hours.")).toBeNull();
  });
});

describe("keeping a model's reasoning out of the speaker", () => {
  const through = (deltas: string[]) => {
    const filter = createThinkFilter();
    return deltas.map(filter).join("");
  };

  it("passes ordinary text straight through", () => {
    expect(through(["It's ", "about four hours."])).toBe("It's about four hours.");
  });

  it("drops a complete think block", () => {
    expect(through(["<think>weighing it up</think>Four hours."])).toBe("Four hours.");
  });

  it("drops one split across many chunks", () => {
    expect(
      through(["<th", "ink>the user said ", "hello</th", "ink>", "Hey there."]),
    ).toBe("Hey there.");
  });

  it("says nothing at all while the reasoning is still open", () => {
    const filter = createThinkFilter();
    expect(filter("<think>still going")).toBe("");
    expect(filter(" and going")).toBe("");
    expect(filter("</think>Done.")).toBe("Done.");
  });

  it("holds back only what could still be an opening tag", () => {
    const filter = createThinkFilter();
    // "<" could begin the tag, so it waits rather than speaking a stray angle.
    expect(filter("5 <")).toBe("5 ");
    expect(filter(" 6")).toBe("< 6");
  });

  it("keeps text either side of the reasoning", () => {
    expect(through(["Right. <think>hmm</think> Four hours."])).toBe(
      "Right.  Four hours.",
    );
  });

  it("handles more than one block", () => {
    expect(through(["<think>a</think>One. <think>b</think>Two."])).toBe(
      "One. Two.",
    );
  });

  it("drops Mistral's bracketed reasoning, however it is cut up", () => {
    expect(through(["[THINK]weighing it up[/THINK]Four hours."])).toBe("Four hours.");
    expect(through([" [TH", "INK]weighing", " it up[/TH", "INK]Four hours."]).trim()).toBe("Four hours.");
  });

  it("starts the answer behind a lone closing tag and says no tag", () => {
    expect(through(["weighing it up</think>Four hours."])).toBe("Four hours.");
    expect(through(["weighing it up", "\n</thi", "nk>\n", "Four hours."])).toBe("weighing it up\n\nFour hours.");
    expect(through(["weighing it up[/THINK]", "Four hours."])).toBe("Four hours.");
    expect(through(["Done. ", "</think>", " Four hours."])).toBe("Done.  Four hours.");
  });

  it("says nothing of a thought that opens inside a sentence and is still open", () => {
    expect(through(["Right. ", "<think>", "hmm", " more"])).toBe("Right. ");
  });

  it("keeps brackets that are part of the answer", () => {
    expect(through(["[The", " answer] is four."])).toBe("[The answer] is four.");
  });
});

describe("speaking an ordinary reply", () => {
  it("never speaks reasoning the model wrote into the reply", async () => {
    const { result, spoken } = run([
      ["<think>", "The user said hello. I should be warm.", "</think>", "Hey there."],
    ]);

    await expect(result).resolves.toMatchObject({ spoken: "Hey there." });
    expect(spoken.join("")).not.toContain("The user said hello");
  });

  it("hands text on as it arrives once the marker is ruled out", async () => {
    const { result, spoken, searched } = run([["It's ", "about ", "four hours."]]);

    await expect(result).resolves.toMatchObject({
      spoken: "It's about four hours.",
      searched: null,
    });
    // The opening was released on its own chunk rather than buffered.
    expect(spoken).toEqual(["It's ", "about ", "four hours."]);
    expect(searched).toEqual([]);
  });

  it("says a reply too short to have ruled the marker out", async () => {
    const { result, spoken } = run([["Se"]]);

    await expect(result).resolves.toMatchObject({ spoken: "Se" });
    expect(spoken).toEqual(["Se"]);
  });

  it("joins the pieces it held while sniffing", async () => {
    const { result, spoken } = run([["S", "e", "arching is ", "not needed."]]);

    await expect(result).resolves.toMatchObject({
      spoken: "Searching is not needed.",
    });
    // Everything held back leaves in one piece, not character by character.
    expect(spoken[0]).toBe("Searching is ");
  });

  it("does not sniff at all when search is off", async () => {
    const search = vi.fn(async () => "");
    const { result, spoken, searched } = run([["SEARCH: berlin weather"]], {
      searchEnabled: false,
      search,
    });

    await expect(result).resolves.toMatchObject({ searched: null });
    expect(spoken).toEqual(["SEARCH: berlin weather"]);
    expect(search).not.toHaveBeenCalled();
    expect(searched).toEqual([]);
  });
});

describe("asking the web before answering", () => {
  it("runs the query and speaks only the second pass", async () => {
    const search = vi.fn(async () => "1. Berlin. Nine degrees and raining.");
    const { result, spoken, searched, bodies } = run(
      [
        ["SEARCH: ", "berlin weather", "\n"],
        ["It's ", "nine degrees and raining."],
      ],
      { search },
    );

    await expect(result).resolves.toMatchObject({
      spoken: "It's nine degrees and raining.",
      searched: "berlin weather",
    });

    expect(search).toHaveBeenCalledWith("berlin weather");
    expect(searched).toEqual(["berlin weather"]);
    // Not one character of the marker line reached the synthesiser.
    expect(spoken.join("")).not.toContain("SEARCH");

    const findings = bodies[1].messages as { role: string; content: string }[];
    expect(findings[findings.length - 1].content).toContain("Nine degrees");
  });

  it("takes the query even when the model never ends the line", async () => {
    const search = vi.fn(async () => "results");
    const { result } = run([["SEARCH: train times"], ["Ten past four."]], {
      search,
    });

    await expect(result).resolves.toMatchObject({ searched: "train times" });
    expect(search).toHaveBeenCalledWith("train times");
  });

  it("tells the model plainly when the web had nothing", async () => {
    const { result, bodies } = run(
      [["SEARCH: nothing at all\n"], ["I couldn't find anything."]],
      { search: async () => "" },
    );

    await result;
    const messages = bodies[1].messages as { role: string; content: string }[];
    expect(messages[messages.length - 1].content).toContain("found nothing");
  });

  it("swallows a second search request instead of looping", async () => {
    const search = vi.fn(async () => "results");
    const { result, spoken } = run(
      [
        ["SEARCH: berlin weather\n"],
        ["SEARCH: berlin weather again\n", "It's nine degrees."],
      ],
      { search },
    );

    await expect(result).resolves.toMatchObject({
      spoken: "It's nine degrees.",
      searched: "berlin weather",
    });
    expect(search).toHaveBeenCalledTimes(1);
    expect(spoken.join("")).not.toContain("SEARCH");
  });

  it("ignores an empty query rather than searching for nothing", async () => {
    const search = vi.fn(async () => "results");
    const { result } = run([["SEARCH:\n", "Sorry, I'm not sure."]], { search });

    await expect(result).resolves.toMatchObject({ searched: null });
    expect(search).not.toHaveBeenCalled();
  });
});

describe("what the model is given to answer from", () => {
  it("puts the system prompt first and the turns after it", async () => {
    const { result, bodies } = run([["Fine."]]);
    await result;

    const messages = bodies[0].messages as { role: string; content: string }[];
    expect(messages[0]).toEqual({ role: "system", content: "be brief" });
    expect(messages[1]).toEqual({ role: "user", content: "hello" });
  });

  it("switches a reasoning model's thinking off, or it spends every spoken token on it", async () => {
    const { result, bodies } = run([["Fine."]]);
    await result;

    // llama-server routes reasoning to reasoning_content, which is never spoken.
    expect(bodies[0].chat_template_kwargs).toEqual({ enable_thinking: false });
    expect(bodies[0].stream).toBe(true);
  });

  it("numbers the results it hands over", () => {
    expect(
      summariseResults([
        { title: "One", snippet: "First." },
        { title: "Two", snippet: "Second." },
      ]),
    ).toBe("1. One. First.\n2. Two. Second.");
  });

  it("keeps only as many results as a spoken answer can use", () => {
    const many = Array.from({ length: 9 }, (_, i) => ({
      title: `T${i}`,
      snippet: "s",
    }));
    expect(summariseResults(many).split("\n")).toHaveLength(5);
  });
});

describe("a model that reasons whatever it is told", () => {
  const events = (...deltas: object[]) => deltas.map((delta) => `data: ${JSON.stringify({ choices: [{ index: 0, delta, finish_reason: null }] })}\n\n`).join("");
  const ending = (reason: string, tokens: number) =>
    `data: ${JSON.stringify({ choices: [{ index: 0, delta: {}, finish_reason: reason }], usage: { completion_tokens: tokens } })}\n\ndata: [DONE]\n\n`;
  const ask = (model: string, onSpeech: (piece: string) => void = () => {}) =>
    generateReply(
      { model, system: "", turns: [{ role: "user", content: "hello" }], searchEnabled: true, signal: new AbortController().signal, search: async () => "" },
      { onSpeech, onSearch: () => {} },
    );

  it("has its reasoning ended by the engine, and room for it where only a provider could", async () => {
    vi.stubGlobal("window", undefined);
    const bodies = installChat([["Fine."], ["Fine."]]);
    await ask("talker");
    await ask("@mistral/mistral-5-nano");
    expect(bodies[0].thinking_budget_tokens).toBe(0);
    expect(bodies[1]).not.toHaveProperty("thinking_budget_tokens");
    // A short answer took up to 1,100 tokens with its reasoning.
    for (const body of bodies) expect(body.max_tokens).toBeGreaterThan(2000);
  });

  it("says how it ended when the reasoning left no room for a word", async () => {
    vi.stubGlobal("window", undefined);
    vi.stubGlobal("fetch", vi.fn(async () => new Response(events({ reasoning_content: "Let me think." }) + ending("length", 200))));
    await expect(ask("talker")).resolves.toEqual({ spoken: "", searched: null, end: { reason: "length", tokens: 200, reasoningChars: 13 } });
  });

  it("is still cut to a spoken length once it answers", async () => {
    vi.stubGlobal("window", undefined);
    installChat([Array.from({ length: 100 }, () => "x".repeat(50))]);
    const reply = await ask("talker");
    expect(reply.spoken).toHaveLength(VOICE_MAX_CHARS);
    expect(reply.end.reason).toBe("cut");
  });

  it("is cut by the length of what it says, not of what it thinks between tags", async () => {
    vi.stubGlobal("window", undefined);
    installChat([["<think>", ...Array.from({ length: 60 }, () => "x".repeat(50)), "</think>", "Paris is the capital."]]);
    const reply = await ask("talker");
    expect(reply.spoken).toBe("Paris is the capital.");
    expect(reply.end.reason).toBe("stop");
  });

  it("is ended when it never stops thinking between tags", async () => {
    vi.stubGlobal("window", undefined);
    installChat([["<think>", ...Array.from({ length: 50 }, () => "x".repeat(1000)), "</think>", "Too late."]]);
    const reply = await ask("talker");
    expect(VOICE_MAX_WRITTEN_CHARS).toBeLessThan(50_000);
    expect(reply).toMatchObject({ spoken: "", end: { reason: "cut" } });
  });

  it("says a tag that is part of the answer when the reasoning came apart", async () => {
    vi.stubGlobal("window", undefined);
    vi.stubGlobal("fetch", vi.fn(async () => new Response(events({ reasoning_content: "Hmm." }, { content: "It ends at\n" }, { content: "</think> there." }) + ending("stop", 9))));
    await expect(ask("talker")).resolves.toMatchObject({ spoken: "It ends at\n</think> there." });
  });

  it("is given up when no word comes in time, but not once it speaks", async () => {
    vi.stubGlobal("window", undefined);
    vi.useFakeTimers();
    try {
      const hang = (first: string) =>
        vi.fn(async (_url: string, init: RequestInit) => {
          const body = new ReadableStream<Uint8Array>({
            start(controller) {
              if (first) controller.enqueue(new TextEncoder().encode(first));
              init.signal!.addEventListener("abort", () => controller.error(new DOMException("aborted", "AbortError")));
              setTimeout(() => {
                if (init.signal!.aborted) return;
                controller.enqueue(new TextEncoder().encode(ending("stop", 5)));
                controller.close();
              }, VOICE_FIRST_WORD_MS * 2);
            },
          });
          return new Response(body);
        });
      vi.stubGlobal("fetch", hang(events({ reasoning_content: "Hmm." })));
      const silent = ask("talker");
      await vi.advanceTimersByTimeAsync(VOICE_FIRST_WORD_MS);
      await expect(silent).resolves.toMatchObject({ spoken: "", end: { reason: "timeout" } });

      vi.stubGlobal("fetch", hang(events({ content: "<think>Hmm." })));
      const thinking = ask("talker");
      await vi.advanceTimersByTimeAsync(VOICE_FIRST_WORD_MS);
      await expect(thinking).resolves.toMatchObject({ spoken: "", end: { reason: "timeout" } });

      vi.stubGlobal("fetch", hang(events({ content: "It is sunny." })));
      const slow = ask("talker");
      await vi.advanceTimersByTimeAsync(VOICE_FIRST_WORD_MS * 2);
      await expect(slow).resolves.toMatchObject({ spoken: "It is sunny.", end: { reason: "stop" } });
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("a voice reply from a provider's model", () => {
  it("never starts the engine", async () => {
    const start = vi.fn(async () => ({ success: true }));
    vi.stubGlobal("window", { draggy: { gguf: { start } } });
    installChat([["Hello"]]);
    const deltas: string[] = [];
    await streamVoiceChat({ model: "@anthropic/claude-x", messages: [{ role: "user", content: "hi" }], onDelta: (delta) => void deltas.push(delta) });
    expect(start).not.toHaveBeenCalled();
    expect(deltas.join("")).toBe("Hello");
  });
});

describe("a voice reply from a provider that fails", () => {
  it("says the provider's error, whether before the stream or inside it", async () => {
    vi.stubGlobal("window", undefined);
    const failure = JSON.stringify({ error: { kind: "provider-unknown-error", providerMessage: "no such key" } });
    vi.stubGlobal("fetch", vi.fn(async () => new Response(failure, { status: 401 })));
    const options = { model: "@openai/gpt-x", messages: [{ role: "user" as const, content: "hi" }], onDelta: () => {} };
    await expect(streamVoiceChat(options)).rejects.toThrow("no such key");

    const event = 'data: {"error":{"kind":"provider-unknown-error","providerMessage":"cut off"}}\n\ndata: [DONE]\n\n';
    vi.stubGlobal("fetch", vi.fn(async () => new Response(event, { status: 200 })));
    await expect(streamVoiceChat(options)).rejects.toThrow("cut off");
  });
});
