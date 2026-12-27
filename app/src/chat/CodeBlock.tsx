import { Fragment, isValidElement, memo, useEffect, useMemo, useState } from "react";
import { MermaidBlock } from "./MermaidBlock";
import SyntaxHighlighter from "react-syntax-highlighter/dist/esm/prism-async";
import ChunkedCode, { type HighlightedCode } from "./ChunkedCode";
import { SYNTAX_THEME } from "./syntaxTheme";
import { Icon } from "../ui";
import { copyText } from "../utils";
import { translate } from "../i18n";
import { requestPrefill, shellForLanguage } from "../terminal/terminalBus";

/** A fenced code block: language, copy button, highlighted source. Its own file because fast
 * refresh wants components or constants exported, not both. */

interface CodeBlockProps {
  language: string;
  value: string;
  /** More code is still coming. */
  live?: boolean;
}

const CODE_STYLE = {
  margin: 0,
  padding: "12px 16px",
  background: "transparent",
  overflowX: "auto",
} as const;

/** How many lines are coloured together while code is still arriving. */
const LIVE_CHUNK_LINES = 40;

/** Finished code longer than this gets its colours a chunk at a time. Shorter code mounts fast enough whole. */
const LONG_CODE_LINES = 120;

function isLongCode(value: string): boolean {
  let lineCount = 1;
  for (let at = value.indexOf("\n"); at !== -1; at = value.indexOf("\n", at + 1)) {
    lineCount += 1;
    if (lineCount > LONG_CODE_LINES) return true;
  }
  return false;
}

/** A constant, so the highlighter does not read the code again on every render. */
const renderChunks = (code: HighlightedCode) => <ChunkedCode {...code} />;

/** The highlighter has one grammar for these and calls it "markup". The label keeps the name they are known by. */
const MARKUP = new Set(["html", "xml", "svg"]);

const Bare = ({ children }: { children?: React.ReactNode }) => <Fragment>{children}</Fragment>;

const CodeChunk = memo(function CodeChunk({ language, value }: CodeBlockProps) {
  return (
    <SyntaxHighlighter style={SYNTAX_THEME} language={language} PreTag={Bare} CodeTag={Bare}>
      {value}
    </SyntaxHighlighter>
  );
});

/** Code still arriving, coloured a few lines at a time so finished lines are never coloured again. */
function LiveCode({ language, value }: CodeBlockProps) {
  const chunks = useMemo(() => {
    const lines = value.split(/(?<=\n)/);
    const joined: string[] = [];
    for (let i = 0; i < lines.length; i += LIVE_CHUNK_LINES) joined.push(lines.slice(i, i + LIVE_CHUNK_LINES).join(""));
    return joined;
  }, [value]);

  return (
    <div style={CODE_STYLE}>
      <code className={`language-${language}`} style={SYNTAX_THEME['code[class*="language-"]']}>
        {chunks.map((chunk, index) => (
          <CodeChunk key={index} language={language} value={chunk} />
        ))}
      </code>
    </div>
  );
}

export const CodeBlock = memo(function CodeBlock({ language, value, live }: CodeBlockProps) {
  const [isCopied, setIsCopied] = useState(false);
  const lang = typeof document !== "undefined" ? document.documentElement.lang || "en" : "en";
  const t = (key: string) => translate(lang, key);

  useEffect(() => {
    if (!isCopied) return;
    const reset = setTimeout(() => setIsCopied(false), 2000);
    return () => clearTimeout(reset);
  }, [isCopied]);

  const copyCode = async () => {
    if (await copyText(value)) setIsCopied(true);
  };

  const runShell = shellForLanguage(language);
  const grammar = MARKUP.has(language) ? "markup" : language;

  return (
    <div dir="ltr" data-code={language} className="my-4 rounded-md overflow-hidden border border-rule bg-surface-base max-w-full">
      <div data-copy-skip className="flex items-center justify-between h-9 ps-4 pe-2 border-b border-rule">
        <span className="font-mono text-[0.75rem] text-text-secondary">{language}</span>
        <div className="flex items-center gap-1">
        {runShell ? (
          <button
            type="button"
            onClick={(event) => {
              // Only a click by a person puts a command on a prompt.
              if (event.isTrusted) requestPrefill({ command: value, shell: runShell });
            }}
            title={t("runInTerminal")}
            className="flex items-center gap-1.5 h-7 px-2 rounded-xs text-[0.75rem] text-text-secondary hover:text-text-primary hover:bg-surface-raised"
          >
            <Icon name="terminal-window" size={14} />
            <span>{t("runInTerminal")}</span>
          </button>
        ) : null}
        <button
          type="button"
          onClick={copyCode}
          className="flex items-center gap-1.5 h-7 px-2 rounded-xs text-[0.75rem] text-text-secondary hover:text-text-primary hover:bg-surface-raised"
        >
          <Icon name={isCopied ? "check" : "copy"} size={14} />
          <span>{isCopied ? t("codeCopied") : t("copyCode")}</span>
        </button>
        </div>
      </div>
      {live ? (
        <LiveCode language={grammar} value={value} />
      ) : isLongCode(value) ? (
        <SyntaxHighlighter
          style={SYNTAX_THEME}
          language={grammar}
          PreTag="div"
          customStyle={CODE_STYLE}
          // Set, because a renderer alone would turn it on and wrap every line in one more element.
          wrapLines={false}
          renderer={renderChunks}
        >
          {value}
        </SyntaxHighlighter>
      ) : (
        <SyntaxHighlighter style={SYNTAX_THEME} language={grammar} PreTag="div" customStyle={CODE_STYLE}>
          {value}
        </SyntaxHighlighter>
      )}
    </div>
  );
});

interface CodeProps {
  className?: string;
  children?: React.ReactNode;
}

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

function normalizePrismLanguage(raw: string): string {
  const lower = String(raw || "").toLowerCase();
  return LANGUAGE_ALIASES[lower] ?? lower;
}

/** The language class markdown gives a fence, read the same way for one that is still open. */
function fenceLanguage(className: string): string | undefined {
  return /language-([A-Za-z0-9_#-]+)/.exec(className)?.[1];
}

/** A fence still being written. It skips markdown, which would read all of its code again for every new word. */
export function OpenCodeFence({ language, code }: { language: string; code: string }) {
  const known = fenceLanguage(`language-${language}`);
  return (
    <pre>
      <CodeBlock language={known ? normalizePrismLanguage(known) : "text"} value={code.replace(/\n$/, "")} live />
    </pre>
  );
}

/** Markdown puts every block of code in a <pre>: fenced with or without a language, or indented.
 * So the <pre> makes the block, and a <code> outside one is inline. */
export function MarkdownPre({ children }: CodeProps) {
  const code = isValidElement<CodeProps>(children) ? children.props : null;
  const text = code?.children ?? "";
  // A <pre> written in HTML with markup inside stays as written.
  if (!code || typeof text !== "string") return <pre>{children}</pre>;

  const value = text.replace(/\n$/, "");
  const language = fenceLanguage(code.className || "");
  if (language === "mermaid") return <pre><MermaidBlock source={value} /></pre>;
  return (
    <pre>
      <CodeBlock language={language ? normalizePrismLanguage(language) : "text"} value={value} />
    </pre>
  );
}

export function MarkdownCode({ children }: CodeProps) {
  return (
    <code className="bg-surface-raised px-1.5 py-0.5 rounded-xs text-[0.875em] font-mono">
      {children}
    </code>
  );
}
