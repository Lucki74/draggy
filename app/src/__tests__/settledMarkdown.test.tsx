// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { cleanup, render } from "@testing-library/react";
import ReactMarkdown from "react-markdown";
import { REHYPE_PLUGINS, REMARK_PLUGINS } from "../chat/markdown";
import { SettledMarkdown } from "../chat/SettledMarkdown";

afterEach(cleanup);

it("renders what react-markdown renders", () => {
  const source = "# Title\n\nText with **bold**, `code` and $x^2$.\n\n| a |\n| - |\n| 1 |";
  const settled = render(<SettledMarkdown source={source} />);
  const plain = render(
    <ReactMarkdown remarkPlugins={REMARK_PLUGINS} rehypePlugins={REHYPE_PLUGINS}>
      {source}
    </ReactMarkdown>,
  );

  expect(settled.container.innerHTML).toBe(plain.container.innerHTML);
});

it("parses a text once for the same components, and again for others", () => {
  // Reading `children` off the paragraph renderer happens on each render, so the parse is seen through the tree it returns.
  const first = { p: vi.fn(({ children }) => <p className="first">{children}</p>) };
  const second = { p: vi.fn(({ children }) => <p className="second">{children}</p>) };
  const source = "A paragraph seen twice.";

  const before = render(<SettledMarkdown source={source} components={first} />);
  const node = first.p.mock.calls[0][0];
  before.unmount();
  render(<SettledMarkdown source={source} components={first} />);
  expect(first.p.mock.calls.at(-1)?.[0]).toBe(node);

  const other = render(<SettledMarkdown source={source} components={second} />);
  expect(other.container.querySelector(".second")).not.toBeNull();
});
