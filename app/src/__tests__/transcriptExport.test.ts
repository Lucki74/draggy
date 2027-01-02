import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { chatToHtml, chatToMarkdown, transcriptFilename } from "../chat/transcriptExport";
import { escapeHtml } from "../utils";
import type { ChatSession, Message, SearchStep } from "../types";

const at = new Date("2026-09-06T12:00:00Z");

function message(partial: Partial<Message>): Message {
  return { id: "m", role: "user", content: "", ...partial };
}

function session(partial: Partial<ChatSession>): ChatSession {
  return { id: "c", title: "A chat", messages: [], updatedAt: 0, isGenerating: false, ...partial };
}

function step(partial: Partial<SearchStep>): SearchStep {
  return { id: "s", type: "command", content: "npm test", ...partial } as SearchStep;
}

const metrics = {
  promptTokens: 120,
  responseTokens: 48,
  promptMs: 300,
  responseMs: 1200,
  loadMs: 0,
  totalMs: 1500,
  tokensPerSecond: 40,
  timeToFirstTokenMs: 210,
  contextWindow: 8192,
  model: "Qwen 3 8B",
  gpuPercent: null,
};

const busy = session({
  title: "Refactor login",
  plan: [
    { id: "p1", text: "Read the auth module", status: "done" },
    { id: "p2", text: "Patch the token check", status: "todo" },
  ],
  messages: [
    message({ id: "u", role: "user", content: "fix the token check", attachments: [{ name: "auth.ts", type: "text", content: "" }] }),
    message({
      id: "a",
      role: "assistant",
      content: "Done, the check is fixed.",
      thinkingContent: "first compare the expiry with now",
      metrics,
      steps: [
        step({ id: "1", type: "command", content: "npm test", stdout: "12 passed", stderr: "one warning" }),
        step({ id: "2", type: "edit_file", content: "src/auth.ts", filepath: "src/auth.ts", before: "if (exp > now)", after: "if (exp >= now)" }),
        step({ id: "3", type: "searching", content: "token expiry", results: [{ title: "JWT", url: "https://example.com/jwt", snippet: "exp claim" }] }),
      ],
    }),
  ],
});

describe("chatToMarkdown", () => {
  it("writes every message under its heading", () => {
    const markdown = chatToMarkdown(busy, { now: at });
    expect(markdown).toContain("# Refactor login");
    expect(markdown).toContain("**You**");
    expect(markdown).toContain("fix the token check");
    expect(markdown).toContain("**Qwen 3 8B**");
    expect(markdown).toContain("Done, the check is fixed.");
    expect(markdown).toContain("*Attached: auth.ts*");
  });

  it("keeps the thinking, the tool steps with their output and the edits", () => {
    const markdown = chatToMarkdown(busy, { now: at });
    expect(markdown).toContain("first compare the expiry with now");
    expect(markdown).toContain("npm test");
    expect(markdown).toContain("12 passed");
    expect(markdown).toContain("one warning");
    expect(markdown).toContain("- if (exp > now)");
    expect(markdown).toContain("+ if (exp >= now)");
    expect(markdown).toContain("https://example.com/jwt");
  });

  it("writes why a step failed", () => {
    const failed = session({
      messages: [message({ role: "assistant", content: "x", steps: [step({ type: "error", reason: "Outside the folder." })] })],
    });
    expect(chatToMarkdown(failed, { now: at })).toContain("Outside the folder.");
  });

  it("writes the plan and the metrics", () => {
    const markdown = chatToMarkdown(busy, { now: at });
    expect(markdown).toContain("- [x] Read the auth module");
    expect(markdown).toContain("- [ ] Patch the token check");
    expect(markdown).toContain("- Tokens per second: 40.0");
    expect(markdown).toContain("- Time to first token: 210 ms");
  });

  it("writes a reply that never arrived and an empty chat", () => {
    const empty = chatToMarkdown(session({ messages: [] }), { now: at });
    expect(empty).toContain("This conversation is empty.");

    const noReply = chatToMarkdown(session({ messages: [message({ role: "assistant", content: "" })] }), { now: at });
    expect(noReply).toContain("*No reply*");
  });

  it("writes the other versions the reader did not see", () => {
    const markdown = chatToMarkdown(
      session({
        messages: [
          message({
            role: "assistant",
            content: "the regenerated one",
            currentVersionIndex: 1,
            versions: [{ content: "the first attempt" }, { content: "the regenerated one" }],
          }),
        ],
      }),
      { now: at },
    );
    expect(markdown).toContain("the regenerated one");
    expect(markdown).toContain("Version 1");
    expect(markdown).toContain("the first attempt");
  });

  it("closes a code block the reply stopped inside, so the rest of the export stays text", () => {
    const markdown = chatToMarkdown(
      session({
        messages: [
          message({ role: "assistant", content: "Here:\n\n```ts\nconst a = 1;", stopped: true }),
          message({ role: "user", content: "next question" }),
        ],
      }),
      { now: at },
    );
    expect(markdown).toContain("const a = 1;\n```\n");
    const before = markdown.slice(0, markdown.indexOf("next question"));
    expect((before.match(/^```/gm) ?? []).length % 2).toBe(0);
  });

  it("leaves a closed code block and a longer closing fence alone", () => {
    const text = "~~~~\ncode\n~~~~~\n\n```\nmore\n```";
    const markdown = chatToMarkdown(session({ messages: [message({ role: "assistant", content: text })] }), { now: at });
    expect(markdown).toContain(`${text}\n`);
    expect(markdown).not.toContain("```\n```");
  });

  it("keeps the blank lines inside code as they were written", () => {
    const code = "import os\n\n\ndef main():\n    pass";
    const markdown = chatToMarkdown(
      session({
        messages: [
          message({ role: "assistant", content: `\n\nFirst.\n\n\nHere:\n\n\`\`\`python\n${code}\n\`\`\`\n\n\n`, steps: [step({ stdout: "one\n\n\n\ntwo" })] }),
        ],
      }),
      { now: at },
    );
    expect(markdown).toContain(code);
    expect(markdown).toContain("one\n\n\n\ntwo");
    // Outside code there is never more than one blank line, however the text ends.
    expect(markdown.replace(code, "").replace("one\n\n\n\ntwo", "")).not.toMatch(/\n{3}/);
  });

  it("carries rounded seconds into the minutes", () => {
    const line = (totalMs: number) => chatToMarkdown(session({ messages: [message({ role: "assistant", content: "ok", metrics: { ...metrics, totalMs } })] }), { now: at });
    expect(line(119_700)).toContain("48 tokens · 2m 0s");
    expect(line(59_700)).toContain("48 tokens · 1m 0s");
    expect(line(59_400)).toContain("48 tokens · 59s");
    expect(line(83_000)).toContain("48 tokens · 1m 23s");
  });

  it("keeps the code fence closed when the output holds backticks", () => {
    const markdown = chatToMarkdown(
      session({
        messages: [message({ role: "assistant", content: "ok", steps: [step({ stdout: "```\nnested\n```" })] })],
      }),
      { now: at },
    );
    expect(markdown).toContain("````text\n```\nnested\n```\n````");
  });
});

describe("chatToHtml", () => {
  it("is a complete page with inline style and no script", () => {
    const html = chatToHtml(busy, { now: at });
    expect(html.startsWith("<!doctype html>")).toBe(true);
    expect(html).toContain('<meta charset="utf-8">');
    expect(html).toContain("<style>");
    expect(html).toContain("prefers-color-scheme: dark");
    expect(html).not.toMatch(/<script/i);
    expect(html).not.toMatch(/<link\b/i);
  });

  it("collapses tool steps into details and colours the edit", () => {
    const html = chatToHtml(busy, { now: at });
    expect(html).toContain('<details class="step">');
    expect(html).toContain('<pre class="del">');
    expect(html).toContain('<pre class="add">');
    expect(html).toContain("12 passed");
    expect(html).toContain('<span class="tn mono">thinking</span>');
  });

  it("renders the reply's Markdown and embeds the fonts", () => {
    const html = chatToHtml(session({ messages: [message({ role: "assistant", content: "**bold** and `code`\n\n- one\n- two" })] }), { now: at });
    expect(html).toContain("<strong>bold</strong>");
    expect(html).toContain("<code>code</code>");
    expect(html).toContain("<li>one</li>");
    expect(html).toContain("@font-face");
    expect(html).toContain("data:font/woff2;base64,");
  });

  it("escapes a closing script tag and every special character in content and title", () => {
    const hostile = `</script><img src=x onerror="alert('x')"> & more`;
    const html = chatToHtml(
      session({
        title: `Bad </script> title`,
        messages: [
          message({
            role: "assistant",
            content: hostile,
            steps: [step({ stdout: "</script>" })],
          }),
        ],
      }),
      { now: at },
    );
    expect(html).not.toContain("</script>");
    expect(html).not.toContain("<img");
    expect(html).toContain("&lt;/script&gt;");
    expect(html).toMatch(/&lt;img src=x onerror=&quot;alert\(&#(39|x27);x&#(39|x27);\)&quot;&gt; &amp; more/);
    expect(html).toContain("<title>Bad &lt;/script&gt; title</title>");
  });

  it("writes the same facts as the markdown", () => {
    const html = chatToHtml(busy, { now: at });
    expect(html).toContain("Read the auth module");
    expect(html).toContain("Patch the token check");
    expect(html).toContain("Tokens per second");
  });
});

describe("escapeHtml", () => {
  it("escapes the five characters that can open markup or end an attribute", () => {
    expect(escapeHtml(`&<>"'`)).toBe("&amp;&lt;&gt;&quot;&#39;");
  });
});

describe("transcriptFilename", () => {
  it("uses the title, the date and the format's extension", () => {
    expect(transcriptFilename(session({ title: "Tax questions" }), "html", at)).toBe("Tax questions 2026-09-06.html");
    expect(transcriptFilename(session({ title: "Tax questions" }), "md", at)).toBe("Tax questions 2026-09-06.md");
  });
});

describe("the date of an export", () => {
  const zone = process.env.TZ;
  beforeAll(() => {
    process.env.TZ = "America/New_York";
  });
  afterAll(() => {
    if (zone === undefined) delete process.env.TZ;
    else process.env.TZ = zone;
  });

  it("is the day on the reader's clock, in the file and in its name", () => {
    const evening = new Date("2026-09-07T01:30:00Z");
    expect(chatToMarkdown(busy, { now: evening })).toContain("exported from Draggy on 2026-09-06");
    expect(chatToHtml(busy, { now: evening })).toContain("2026-09-06");
    expect(transcriptFilename(session({ title: "Tax questions" }), "md", evening)).toBe("Tax questions 2026-09-06.md");
  });
});

describe("a thought in an export", () => {
  const typed = '<div style="padding: 20px">Card</div>\n\n**bold** ![chart](https://example.com/chart.png)\n```\ncode\n```';
  const thought = session({ messages: [message({ role: "assistant", content: "Done.", steps: [step({ type: "thinking", content: typed })] })] });

  it("stays plain text in HTML and PDF", () => {
    const html = chatToHtml(thought, { now: at });
    expect(html).toContain(`<pre>${escapeHtml(typed)}</pre>`);
    expect(html).not.toContain("<strong>");
    expect(html).not.toContain('href="https://example.com/chart.png"');
  });

  it("stands in a fence of its own in Markdown", () => {
    const markdown = chatToMarkdown(thought, { now: at });
    expect(markdown).toContain(`\`\`\`\`text\n${typed}\n\`\`\`\``);
    expect(markdown.split("**bold**")).toHaveLength(2);
  });

  it("is left out when thinking is", () => {
    expect(chatToMarkdown(thought, { now: at, thinking: false })).not.toContain("bold");
    expect(chatToHtml(thought, { now: at, thinking: false })).not.toContain("bold");
  });
});

describe("pictures placed in a reply", () => {
  const drew = (file: string): SearchStep =>
    step({ id: file, type: "image", content: "", image: { prompt: file, status: "done", path: `C:/private/${file}`, location: "created" } });
  const reply = (content: string, steps: SearchStep[] = [], more: Partial<Message> = {}) => message({ id: "a", role: "assistant", content, steps, ...more });
  const asked = message({ content: "Draw it", attachments: [{ name: "sketch.png", type: "image/png", content: "AAAA" }] });
  const exported = (messages: Message[], options = {}) => {
    const chat = session({ messages });
    return [chatToMarkdown(chat, { now: at, steps: false, ...options }), chatToHtml(chat, { now: at, steps: false, ...options })];
  };

  it("stand as their title and file name, without the mark or the folder", () => {
    const [markdown, html] = exported([asked, reply("Look:\n\n{image}img_2|Red fox{image}\n\nNice? {image}img_1{image}", [drew("fox.png")])]);
    expect(markdown).toContain("Look:\n\n*Picture: Red fox (fox.png)*\n\nNice?");
    expect(markdown).toContain("*Picture: sketch.png*");
    expect(html).toContain("<em>Picture: Red fox (fox.png)</em>");
    for (const text of [markdown, html]) {
      expect(text).not.toContain("{image}");
      expect(text).not.toContain("private");
    }
  });

  it("are named when the model wrote plain Markdown or a created file, and left out when the chat has none", () => {
    const [markdown] = exported([reply('![Fox](img_1)\n\n{image}created/cat.png|A [small] cat{image}\n\n{image}img_9|Ghost{image}\n\nEnd', [drew("fox.png")])]);
    expect(markdown).toContain("*Picture: Fox (fox.png)*\n\n*Picture: A \\[small\\] cat (cat.png)*\n\nEnd");
  });

  it("keep their address when they are from the web", () => {
    const [markdown] = exported([reply("{image}https://example.com/a.png|A tower{image}")]);
    expect(markdown).toContain('![A tower](<https://example.com/a.png> "A tower")');
  });

  it("leave code and what the user typed as written", () => {
    const [markdown] = exported([message({ content: "What is {image}img_1{image}?" }), reply("Write `{image}img_1{image}`.", [drew("fox.png")])]);
    expect(markdown).toContain("What is {image}img_1{image}?");
    expect(markdown).toContain("Write `{image}img_1{image}`.");
  });

  it("are named in text written between tool calls", () => {
    const steps = [drew("fox.png"), step({ id: "t", type: "text", content: "First:\n\n{image}img_1|Fox{image}" })];
    const [markdown, html] = exported([reply("Done.", steps)], { steps: true });
    expect(markdown).toContain("First: *Picture: Fox (fox.png)*");
    expect(html).not.toContain("{image}");
  });

  it("are counted along the version they belong to", () => {
    const mark = "{image}img_1|Shown{image}";
    const later = (steps: SearchStep[]) => [message({ id: "u2", content: "Again" }), reply("{image}img_2|Later{image}", steps, { id: "b" })];
    const versions = [
      { content: mark, steps: [drew("old.png")], tail: later([drew("after-old.png")]) },
      { content: mark, steps: [drew("new.png")] },
    ];
    const [markdown] = exported([message({ content: "Draw" }), reply(mark, versions[1].steps, { versions, currentVersionIndex: 1 } as Partial<Message>), ...later([drew("after-new.png")])]);
    expect(markdown.match(/Picture: .*?\)/g)).toEqual(["Picture: Shown (new.png)", "Picture: Shown (old.png)", "Picture: Later (after-new.png)"]);

    const [back] = exported([message({ content: "Draw" }), reply(mark, versions[1].steps, { versions, currentVersionIndex: 0 } as Partial<Message>)]);
    expect(back.match(/Picture: .*?\)/g)).toEqual(["Picture: Shown (old.png)", "Picture: Shown (new.png)", "Picture: Later (after-old.png)"]);
  });
});
