// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { AnswerImage } from "../chat/AnswerImage";
import { sanitizeHtml } from "../chat/htmlPreview";

// A web address in an answer can carry data out, so nothing on the web loads until the user asks.

afterEach(cleanup);

describe("a web picture in an answer", () => {
  it("waits for a click before it loads", () => {
    const { container } = render(<AnswerImage src="https://evil.example/x.png?d=secret" />);
    expect(container.querySelector("img")).toBeNull();
    fireEvent.click(screen.getByRole("button"));
    expect(container.querySelector("img")?.getAttribute("src")).toBe("https://evil.example/x.png?d=secret");
  });
});

describe("an HTML preview", () => {
  it("drops web image sources and keeps inline ones and links", () => {
    const html = sanitizeHtml(
      '<img src="https://evil.example/?d=1"><img src="data:image/png;base64,AAAA"><a href="https://ok.example">x</a>',
    );
    expect(html).not.toContain("evil.example");
    expect(html).toContain("data:image/png;base64,AAAA");
    expect(html).toContain('href="https://ok.example"');
  });
});
