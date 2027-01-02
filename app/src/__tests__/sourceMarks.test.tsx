// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import MessageItem from "../chat/MessageItem";
import { chatToMarkdown, visibleText } from "../chat/export";
import { toMarkdown } from "../chat/copyMarkdown";
import { closeOpenMarks } from "../chat/openMarks";
import { replyHtml } from "../chat/replyHtml";
import { withoutMarks } from "../research/webMarks";
import { defaultSettings } from "../app/settings";
import type { ChatSession, Message, SearchStep } from "../types";

vi.mock("../chat/SpeechActions", () => ({ SpeechActions: ({ text }: { text: string }) => <output data-testid="spoken" data-text={text} /> }));

const read = (id: string, url: string, title: string, passages: string[][]): SearchStep =>
  ({ id: `step-${id}`, type: "reading", content: "Read", isComplete: true, url, cited: { id, title, url, passages } }) as SearchStep;

const museum = read("s1", "https://citymuseum.example/visit", "Opening hours", [["Open today from 10 am to 6 pm.", "Entry is free on Mondays."], ["Last admission is at 5 pm."]]);
const paper = read("s2", "https://www.harbourtimes.example/paintings", "Forty paintings", [["It shows 40 paintings."]]);
const unused = read("s3", "https://unused.example/", "Never cited", []);

const reply = (textContent: string, steps: SearchStep[] = [museum, paper, unused]): Message =>
  ({ id: "a1", role: "assistant", content: "raw", textContent, steps }) as Message;

const copy = vi.fn(async () => {});

const show = (message: Message, isGenerating = false) =>
  render(
    <MessageItem
      msg={message}
      idx={0}
      isGenerating={isGenerating}
      isLast
      copiedIndex={null}
      copyToClipboard={copy}
      settings={{ ...defaultSettings, language: "en" }}
      onEditMessage={vi.fn()}
      onRegenerate={vi.fn()}
      onSwitchVersion={vi.fn()}
    />,
  );

const mark = (name: RegExp) => screen.getByRole("link", { name });

beforeEach(() => vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} })));
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  copy.mockClear();
});

describe("marks in a web answer", () => {
  it("name the site, open the page and show its title, address and passages", () => {
    show(reply("The museum is open until 6 pm and free on Mondays. [s1.1]"));
    const link = mark(/citymuseum\.example: Opening hours/);
    expect(link.textContent).toBe("citymuseum.example");
    expect(link.getAttribute("href")).toBe("https://citymuseum.example/visit");
    expect(screen.queryByRole("tooltip")).toBeNull();
    fireEvent.mouseEnter(link);
    const card = within(screen.getByRole("tooltip"));
    for (const line of ["Opening hours", "citymuseum.example/visit", "Open today from 10 am to 6 pm.", "Entry is free on Mondays."]) expect(card.getByText(line)).toBeTruthy();
    expect(card.queryByText("Last admission is at 5 pm.")).toBeNull();
    fireEvent.mouseLeave(link);
    act(() => link.focus());
    expect(link.getAttribute("aria-describedby")).toBe(screen.getByRole("tooltip").id);
  });

  it("name the host that answers, whatever the address is made to look like", () => {
    show(reply("The museum is open until 6 pm. [s1.1]", [read("s1", "https://citymuseum.example@other.example/visit", "City Museum", [["Open until 6 pm."]])]));
    const link = mark(/^other\.example: City Museum$/);
    fireEvent.mouseEnter(link);
    expect(within(screen.getByRole("tooltip")).getByText("other.example/visit")).toBeTruthy();
  });

  it("keep the end of a long host, where its real name is", () => {
    show(reply("The museum is open until 6 pm. [s1.1]", [read("s1", "https://www.citymuseum.example.visit.opening.hours.other.example/", "City Museum", [["Open until 6 pm."]])]));
    expect(mark(/City Museum/).textContent).toMatch(/^….*\.other\.example$/);
  });

  it("stand together as one when two pages say it, each named by its address", () => {
    show(reply("It shows 40 paintings. [s2.1,s1.2]"));
    const link = mark(/harbourtimes\.example: Forty paintings, citymuseum\.example/);
    expect(link.textContent).toBe("harbourtimes.example+1");
    fireEvent.mouseEnter(link);
    expect(within(screen.getByRole("tooltip")).getByText("Last admission is at 5 pm.")).toBeTruthy();
  });

  it("are followed by the pages that were used, once the answer is done", () => {
    const message = reply("The museum is open until 6 pm. [s1.1] It shows 40 paintings. [s2.1]");
    show(message, true);
    expect(screen.queryByText("Sources")).toBeNull();
    cleanup();
    show(message);
    const line = within(screen.getByText("Sources").parentElement!);
    expect(line.getAllByRole("link").map((link) => link.textContent)).toEqual([expect.stringContaining("citymuseum.example"), expect.stringContaining("harbourtimes.example")]);
  });

  it("stay whole while the sentence after them is written with open signs of its own", () => {
    expect(closeOpenMarks("Open until 6 pm. [s1.1] The **last adm")).toBe("Open until 6 pm. [s1.1] The **last adm**");
    show(reply("Open until 6 pm. [s1.1] The **last adm"), true);
    expect(mark(/citymuseum\.example: Opening hours/).textContent).toBe("citymuseum.example");
    expect(document.body.textContent).not.toMatch(/\[s1|\*\*/);
  });

  it("leave a reply without any as it was", () => {
    show(reply("Row [s1.2] of the table.", [{ id: "x", type: "reading", content: "Read", isComplete: true, url: "https://old.example/" } as SearchStep]));
    expect(screen.getByText("Row [s1.2] of the table.")).toBeTruthy();
    expect(screen.queryByText("Sources")).toBeNull();
  });
});

describe("a marked answer outside the chat", () => {
  const message = reply("Open until 6 pm. [s1.1] It shows `x[s1.1]` and 40 paintings. [s2.1,s1.2]");
  const linked =
    "Open until 6 pm. ([citymuseum.example](https://citymuseum.example/visit)) It shows `x[s1.1]` and 40 paintings. " +
    "([harbourtimes.example](https://www.harbourtimes.example/paintings), [citymuseum.example](https://citymuseum.example/visit))";

  it("is copied with links in place of the marks", () => {
    show(message);
    fireEvent.click(screen.getByRole("button", { name: "Copy reply" }));
    expect(copy).toHaveBeenCalledWith(linked, 0, true);
  });

  it("is read aloud without the marks", () => {
    show(message);
    expect(screen.getByTestId("spoken").dataset.text).toBe("Open until 6 pm. It shows `x[s1.1]` and 40 paintings.");
  });

  it("is pasted into an e-mail with the same links", () => {
    const html = replyHtml(linked);
    expect(html).toContain('<a href="https://citymuseum.example/visit">citymuseum.example</a>');
    expect(html).toContain("<code>x[s1.1]</code>");
  });

  it("is exported with the same links", () => {
    expect(visibleText(message)).toBe(linked);
    expect(chatToMarkdown({ id: "c", title: "T", messages: [message] } as unknown as ChatSession)).toContain(linked);
  });

  it("keeps the link when a part is selected and copied", () => {
    const { container } = show(reply("It shows 40 paintings. [s2.1,s1.2]"));
    expect(toMarkdown(container.querySelector(".markdown-body")!)).toContain("It shows 40 paintings. [harbourtimes.example](https://www.harbourtimes.example/paintings)");
  });

  it("writes an address with brackets so that the link survives", () => {
    const page = read("s1", "https://wiki.example/Tern_(bird)", "Tern", [["Terns are birds."]]);
    expect(visibleText(reply("Terns are birds. [s1.1]", [page]))).toBe("Terns are birds. ([wiki.example](https://wiki.example/Tern_%28bird%29))");
  });

  it("is plain text in a search result", () => {
    expect(withoutMarks("Open. [s1.1] Free. [s1.2]", [museum])).toBe("Open. Free.");
    expect(withoutMarks("Row [s1.1]", [])).toBe("Row [s1.1]");
  });
});
