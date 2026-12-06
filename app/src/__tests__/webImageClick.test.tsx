// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { AnswerImage } from "../chat/AnswerImage";
import { sanitizeHtml } from "../chat/htmlPreview";
import { uiText } from "../i18n";

// A web address in an answer can carry data out, so nothing on the web loads until the user asks.

afterEach(cleanup);

describe("a web picture in an answer", () => {
  it("waits for a click before it loads", () => {
    const { container } = render(<AnswerImage src="https://evil.example/x.png?d=secret" />);
    expect(container.querySelector("img")).toBeNull();
    fireEvent.click(screen.getByRole("button"));
    expect(container.querySelector("img")?.getAttribute("src")).toBe("https://evil.example/x.png?d=secret");
  });

  it("from a trusted host over https loads at once and sends no referrer", () => {
    for (const src of ["https://upload.wikimedia.org/a.png", "https://UPLOAD.Wikimedia.org/a.png"]) {
      const { container } = render(<AnswerImage src={src} />);
      expect(screen.queryByText(uiText("imageWebLoad"))).toBeNull();
      expect(container.querySelector("img")?.getAttribute("referrerpolicy")).toBe("no-referrer");
      cleanup();
    }
  });

  it("from a lookalike host, an image proxy, over http or on another port still waits for a click", () => {
    for (const src of [
      "https://upload.wikimedia.org.evil.com/a.png",
      "https://evil-upload.wikimedia.org/a.png",
      "https://sub.upload.wikimedia.org/a.png",
      "https://upload.wikimedia.org@evil.com/a.png",
      "https://user@upload.wikimedia.org/a.png",
      "http://upload.wikimedia.org/a.png",
      "https://upload.wikimedia.org:8443/a.png",
      "https://images.unsplash.com/photo-123?mark=https://attacker.example/secret.png",
    ]) {
      const { container } = render(<AnswerImage src={src} />);
      expect(container.querySelector("img"), src).toBeNull();
      expect(screen.getByText(uiText("imageWebLoad"))).toBeTruthy();
      cleanup();
    }
  });

  it("asks again when the address changes", () => {
    const { container, rerender } = render(<AnswerImage src="https://upload.wikimedia.org/a.png" />);
    expect(container.querySelector("img")).not.toBeNull();
    rerender(<AnswerImage src="https://evil.example/a.png?d=1" />);
    expect(container.querySelector("img")).toBeNull();
    fireEvent.click(screen.getByRole("button"));
    expect(container.querySelector("img")).not.toBeNull();
    rerender(<AnswerImage src="https://evil.example/b.png?d=2" />);
    expect(container.querySelector("img")).toBeNull();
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
