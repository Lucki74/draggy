import { describe, expect, it } from "vitest";
import {
  FileStreamingArgsReader,
  TOOL_CLOSER_RE,
  TOOL_MARKER_OVERLAP,
  TOOL_MARKER_RE,
  createToolParser,
  extractFileStreamingArgs,
  extractThought,
  parseToolCall,
} from "../toolParsing";

import {
  LEAKED_SYNTAX_FIXTURES,
  NON_TOOL_FIXTURES,
  PRESERVED_JSON_FIXTURES,
  THINK_FIXTURES,
  TOOL_CALL_FIXTURES,
} from "./fixtures/toolCalls";

const NAMES = [
  "search_library",
  "search_web",
  "read_url",
  "browser_navigate",
  "browser_get_elements",
  "browser_click",
  "browser_type",
  "browser_press_key",
  "browser_get_text",
  "browser_close",
  "create_file",
  "run_code",
];

const parser = createToolParser(NAMES);

describe("detecting tool calls the models actually emit", () => {
  for (const fixture of TOOL_CALL_FIXTURES) {
    it(`recognises ${fixture.label}`, () => {
      const detected = parser.detect(fixture.raw);
      expect(detected, `no call detected in: ${fixture.raw}`).not.toBeNull();

      const { name, args } = parseToolCall(detected as string);
      expect(name).toBe(fixture.expect.name);
      expect(args).toEqual(fixture.expect.args);
    });
  }
});

describe("not mistaking ordinary text for a tool call", () => {
  for (const fixture of NON_TOOL_FIXTURES) {
    it(`leaves ${fixture.label} alone`, () => {
      expect(parser.detect(fixture.raw)).toBeNull();
    });
  }
});

describe("a bare call whose arguments nest", () => {
  it("keeps the whole object", () => {
    const raw = 'Sure. {"name": "search_web", "args": {"query": "x", "filter": {"site": "a"}, "n": 2}} done';
    const detected = parser.detect(raw);
    expect(detected).not.toBeNull();
    expect(parseToolCall(detected as string).args).toEqual({ query: "x", filter: { site: "a" }, n: 2 });
  });
});

describe("stripping tool syntax out of the visible reply", () => {
  for (const fixture of TOOL_CALL_FIXTURES) {
    if (fixture.visible === undefined) continue;

    it(`hides ${fixture.label} from the user`, () => {
      expect(parser.strip(fixture.raw)).toBe(fixture.visible);
    });
  }

  it("never leaves a raw JSON tool body on screen", () => {
    for (const fixture of TOOL_CALL_FIXTURES) {
      const visible = parser.strip(fixture.raw);
      expect(visible).not.toContain('"name"');
      expect(visible).not.toContain("</tool>");
      expect(visible).not.toContain("<think>");
    }
  });

  it("keeps ordinary prose intact", () => {
    const prose = "The capital of France is Paris.";
    expect(parser.strip(prose)).toBe(prose);
  });

  it("keeps a code block that merely mentions a tool name", () => {
    const source = "```python\ndef search_web(q):\n    pass\n```";
    expect(parser.strip(source)).toContain("def search_web(q):");
  });
});

describe("streaming safety", () => {
  it("flags a complete marker sitting at the end of a chunk", () => {
    const chunk = "Looking that up now. <tool";
    expect(TOOL_MARKER_RE.test(chunk.slice(-TOOL_MARKER_OVERLAP))).toBe(true);
  });

  it("does not flag a marker that is still only half arrived", () => {
    expect(TOOL_MARKER_RE.test("Looking that up now. <to")).toBe(false);
  });

  it("the overlap window is wide enough for the longest marker", () => {
    const longest = "<browser_";
    expect(TOOL_MARKER_OVERLAP).toBeGreaterThanOrEqual(longest.length);
  });

  it("finds a marker split across a chunk boundary using the overlap", () => {
    const first = "I will search. <sea";
    const second = 'rch_web>{"query": "x"}</search_web>';

    const scanFrom = Math.max(0, first.length - TOOL_MARKER_OVERLAP);
    const joined = first + second;

    expect(TOOL_MARKER_RE.test(joined.slice(scanFrom))).toBe(true);
    expect(parser.detect(joined)).not.toBeNull();
  });

  it("detects a call only once the tag is complete", () => {
    const partial = '<tool>{"name": "search_web", "args": {"query": "half';
    expect(parser.detect(partial)).toBeNull();

    const complete = partial + '-written"}}</tool>';
    expect(parser.detect(complete)).not.toBeNull();
  });
});

describe("extracting reasoning", () => {
  for (const fixture of THINK_FIXTURES) {
    it(`handles ${fixture.label}`, () => {
      expect(extractThought(fixture.raw)).toBe(fixture.thought);
    });
  }
});

describe("registry-driven names", () => {
  it("does not detect a tool that is not registered", () => {
    const narrow = createToolParser(["search_web"]);
    expect(narrow.detect("<run_code>print(1)</run_code>")).toBeNull();
  });

  it("detects a tool registered at runtime", () => {
    const extended = createToolParser(["search_web", "mcp_lookup"]);
    const detected = extended.detect('<mcp_lookup>{"query": "x"}</mcp_lookup>');

    expect(detected).not.toBeNull();
    expect(parseToolCall(detected as string).name).toBe("mcp_lookup");
  });

  it("survives a tool name containing regex metacharacters", () => {
    const odd = createToolParser(["weird.tool+name"]);
    expect(() => odd.detect("nothing here")).not.toThrow();
    expect(odd.detect("nothing here")).toBeNull();
  });

  it("handles an empty registry without matching everything", () => {
    const empty = createToolParser([]);
    expect(empty.detect("<search_web>x</search_web>")).toBeNull();
    expect(empty.strip("plain text")).toBe("plain text");
  });
});

describe("parseToolCall tolerance", () => {
  it("strips a json fence", () => {
    expect(parseToolCall('```json\n{"name":"a","args":{}}\n```').name).toBe("a");
  });

  it("strips a bare fence", () => {
    expect(parseToolCall('```\n{"name":"b","args":{}}\n```').name).toBe("b");
  });

  it("returns nothing for unparseable input", () => {
    expect(parseToolCall("not json at all")).toEqual({});
  });

  it("accepts parameters as an alias for args", () => {
    expect(parseToolCall('{"name":"c","parameters":{"q":1}}').args).toEqual({ q: 1 });
  });
});

describe("hiding tool-call envelopes that native models echo into the reply", () => {
  for (const fixture of LEAKED_SYNTAX_FIXTURES) {
    it(`hides ${fixture.label}`, () => {
      expect(parser.strip(fixture.raw)).toBe(fixture.visible);
    });
  }

  it("never leaves a function envelope on screen", () => {
    for (const fixture of LEAKED_SYNTAX_FIXTURES) {
      const visible = parser.strip(fixture.raw);
      expect(visible).not.toContain('"type"');
      expect(visible).not.toContain('"function"');
      expect(visible).not.toContain("}}}");
    }
  });
});

describe("not destroying JSON the user actually wants to see", () => {
  for (const fixture of PRESERVED_JSON_FIXTURES) {
    it(`keeps ${fixture.label}`, () => {
      expect(parser.strip(fixture.raw)).toContain(fixture.keep);
    });
  }
});

describe("extracting streaming file creation arguments", () => {
  it("extracts filename and unescaped content from partial arguments", () => {
    const raw = '{"filename": "test.txt", "content": "hello\\nworld';
    const { filename, content } = extractFileStreamingArgs(raw);
    expect(filename).toBe("test.txt");
    expect(content).toBe("hello\nworld");
  });

  it("handles path parameter as alternative to filename", () => {
    const raw = '{"path": "src/App.tsx", "content": "const x = 1;';
    const { filename, content } = extractFileStreamingArgs(raw);
    expect(filename).toBe("src/App.tsx");
    expect(content).toBe("const x = 1;");
  });

  it("extracts filename before content starts streaming", () => {
    const raw = '{"filename": "report.docx"';
    const { filename, content } = extractFileStreamingArgs(raw);
    expect(filename).toBe("report.docx");
    expect(content).toBeUndefined();
  });

  it("unescapes quotes, slashes, and unicode entities in content", () => {
    const raw = '{"filename": "data.json", "content": "{\\"title\\": \\"caf\\u00e9\\", \\"path\\": \\"C:\\\\test\\"}';
    const { filename, content } = extractFileStreamingArgs(raw);
    expect(filename).toBe("data.json");
    expect(content).toBe('{"title": "café", "path": "C:\\test"}');
  });



});



describe("calls shown inside a fenced block", () => {
  it("leaves an example in prose alone", () => {
    const raw = 'You could call it like this:\n```json\n{"name": "search_web", "args": {"query": "x"}}\n```\nbut I will not.';
    expect(parser.detect(raw)).toBeNull();
  });
  it("still reads a reply that is only a fenced call", () => {
    const raw = '```json\n{"name": "search_web", "args": {"query": "x"}}\n```';
    expect(parser.detect(raw)).not.toBeNull();
  });
});

/** A small seeded generator, so a failing random case can be run again. */
function seededRandom(seed: number): (limit: number) => number {
  let state = seed;
  return (limit) => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return Math.floor((state / 2 ** 32) * limit);
  };
}

describe("reading a streaming file call chunk by chunk", () => {
  const content = 'const a = "x\\y";\n\tif (a) { b(["{", "}"]); }\n// caf\u00e9 \ud83d\ude00 </tool> `tick`\r\n';
  const args = JSON.stringify({ filename: "src/a.ts", content });
  const escaped = args.replace("\u00e9", "\\u00e9").replace("\ud83d\ude00", "\\ud83d\\ude00");
  const CALLS: Record<string, string> = {
    "native arguments": args,
    "native arguments with unicode escapes": escaped,
    "content before the name": JSON.stringify({ content, path: "a.ts" }),
    "a tagged call": `Writing it now.\n<tool>{"name": "create_file", "args": ${escaped}}</tool>`,
    "a bare call using arguments": `{"name": "create_file", "arguments": ${args}}`,
    "a bare call using parameters": `{"name": "create_file", "parameters": ${args}} done`,
    "a shorthand tag": `<create_file>${args}</create_file>`,
    "a fenced call": `<tool>\n\`\`\`json\n{"name": "create_file", "args": ${args}}\n\`\`\`\n</tool>`,
    "a brace in the prose before the call": `Use {} here. <tool>{"name": "create_file", "args": ${args}}</tool>`,
    "a call that stops being JSON": `{"filename": "a.ts", "content": "x" oops "y": 1}`,
    "no call at all": "Just prose about create_file.",
  };

  for (const [label, raw] of Object.entries(CALLS)) {
    it(`matches the one-shot read at every cut of ${label}`, () => {
      const byCharacter = new FileStreamingArgsReader();
      for (let end = 1; end <= raw.length; end++) {
        const prefix = raw.slice(0, end);
        expect(byCharacter.read(prefix), `cut at ${end}`).toEqual(extractFileStreamingArgs(prefix));
      }
    });

    it(`matches the one-shot read for random chunks of ${label}`, () => {
      const random = seededRandom(raw.length);
      for (let round = 0; round < 50; round++) {
        const reader = new FileStreamingArgsReader();
        for (let end = 0; end < raw.length; ) {
          end = Math.min(raw.length, end + 1 + random(12));
          const prefix = raw.slice(0, end);
          expect(reader.read(prefix), `round ${round}, cut at ${end}`).toEqual(extractFileStreamingArgs(prefix));
        }
      }
    });
  }

  it("starts over when it is handed another call", () => {
    const reader = new FileStreamingArgsReader();
    reader.read('<tool>{"name": "create_file", "args": {"filename": "first.txt", "content": "first body');
    const next = '<tool>{"name": "create_file", "args": {"filename": "b.txt", "content": "se';
    expect(reader.read(next)).toEqual({ filename: "b.txt", content: "se" });
  });

  it("scans each character a fixed number of times however many chunks carry it", () => {
    const body = JSON.stringify({ filename: "big.ts", content: content.repeat(400) });
    const wrapped = `<tool>{"name": "create_file", "args": ${body}}</tool>`;
    const scannedFor = (raw: string) => {
      const reader = new FileStreamingArgsReader();
      for (let end = 4; end < raw.length; end += 4) reader.read(raw.slice(0, end));
      reader.read(raw);
      return reader.scanned;
    };
    expect(scannedFor(body)).toBe(body.length);
    // The wrapper is scanned once and the arguments inside it once more.
    expect(scannedFor(wrapped)).toBeLessThanOrEqual(2 * wrapped.length);
  });
});

describe("the characters that can finish a call", () => {
  /** Every chunk that turns "no call" into a call has to carry a closer, or the loop would miss it. */
  const expectCloserOnDetection = (raw: string) => {
    let before = parser.detect("");
    for (let end = 1; end <= raw.length; end++) {
      const after = parser.detect(raw.slice(0, end));
      if (before === null && after !== null) {
        expect(TOOL_CLOSER_RE.test(raw[end - 1]), `"${raw[end - 1]}" finished ${raw.slice(0, end)}`).toBe(true);
      }
      before = after;
    }
  };

  for (const fixture of [...TOOL_CALL_FIXTURES, ...NON_TOOL_FIXTURES, ...LEAKED_SYNTAX_FIXTURES]) {
    it(`covers ${fixture.label}`, () => {
      expectCloserOnDetection(fixture.raw);
      expectCloserOnDetection(`\`\`\`\n${fixture.raw}\n\`\`\`\nThen: ${fixture.raw}`);
    });
  }

  it("covers random mixes of call fragments, fences and prose", () => {
    const fragments = [
      "<tool>", "</tool>", "</TOOL_CALL>", "<function>", "</invoke>", "<search_web>", "</search_web>", "<search_web ",
      "<tool search_web=", '{"name": "search_web", "args": ', '{"query": "x"}', '{"query": {"a": 1}', "{", "}", " }", ">",
      "/>", "```", "`", "``", "json", "\n", " ", "prose", '"', "__DRAGGY_FENCE_0__",
    ];
    const random = seededRandom(7);
    let detected = 0;
    for (let round = 0; round < 3000; round++) {
      const raw = Array.from({ length: 2 + random(9) }, () => fragments[random(fragments.length)]).join("");
      if (parser.detect(raw) !== null) detected++;
      expectCloserOnDetection(raw);
    }
    expect(detected).toBeGreaterThan(100);
  });
});
