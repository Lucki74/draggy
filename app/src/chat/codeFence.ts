import { isValidElement, type ReactNode } from "react";

/** Reads what Markdown made of a fence. */

const LANGUAGE_ALIASES: Record<string, string> = {
  ts: "typescript",
  js: "javascript",
  py: "python",
  rs: "rust",
  cs: "csharp",
  sh: "bash",
  zsh: "bash",
  ps1: "powershell",
  yml: "yaml",
  docker: "dockerfile",
};

/** Shown as the picture they make. */
export const DRAWN_LANGUAGES = new Set(["html", "svg"]);

/** The language class markdown gives a fence, read the same way for one that is still open. */
export function fenceLanguage(className: string): string {
  const written = /language-([A-Za-z0-9_#-]+)/.exec(className)?.[1].toLowerCase();
  return written ? (LANGUAGE_ALIASES[written] ?? written) : "text";
}

/** Whether rehypeClosedFences() has marked the code in this <pre>. */
export const isClosedFence = (children: ReactNode): boolean => isValidElement<{ "data-closed"?: string }>(children) && children.props["data-closed"] !== undefined;

/** The code in a <pre>, or null when it holds markup of its own. */
export function readFence(children: ReactNode): { language: string; value: string } | null {
  const code = isValidElement<{ className?: string; children?: ReactNode }>(children) ? children.props : null;
  const text = code?.children ?? "";
  if (!code || typeof text !== "string") return null;
  return { language: fenceLanguage(code.className ?? ""), value: text.replace(/\n$/, "") };
}
