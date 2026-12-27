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

/** The language class markdown gives a fence, read the same way for one that is still open. */
export function fenceLanguage(className: string): string {
  const written = /language-([A-Za-z0-9_#-]+)/.exec(className)?.[1].toLowerCase();
  return written ? (LANGUAGE_ALIASES[written] ?? written) : "text";
}

/** The code in a <pre>, or null when it holds markup of its own. */
export function readFence(children: ReactNode): { language: string; value: string } | null {
  const code = isValidElement<{ className?: string; children?: ReactNode }>(children) ? children.props : null;
  const text = code?.children ?? "";
  if (!code || typeof text !== "string") return null;
  return { language: fenceLanguage(code.className ?? ""), value: text.replace(/\n$/, "") };
}
