import { Fragment, memo, useEffect, useMemo, useState, type ReactNode } from "react";
import { MermaidBlock } from "./MermaidBlock";
import SyntaxHighlighter from "react-syntax-highlighter/dist/esm/prism-async";
import ChunkedCode, { type HighlightedCode } from "./ChunkedCode";
import { fenceLanguage, readFence } from "./codeFence";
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
  /** More buttons, before Copy. */
  actions?: ReactNode;
  /** What is shown in place of the code. Copying gives the code all the same. */
  drawn?: ReactNode;
}

const CODE_STYLE = {
  margin: 0,
  padding: "12px 16px",
  background: "transparent",
  overflowX: "auto",
} as const;

export const HEADER_BUTTON =
  "flex items-center gap-1.5 h-7 px-2 rounded-xs text-[0.75rem] text-text-secondary hover:text-text-primary hover:bg-surface-raised";

const CODE_BLOCK = "my-4 rounded-md overflow-hidden border border-rule bg-surface-base";
const CODE_HEADER = "h-9 ps-4 pe-2 border-b border-rule";
/** A drawing stands in the chat like the text around it, and its buttons come when the pointer or the focus does. */
const DRAWN_BLOCK = "group/drawn mt-2 mb-6";
const DRAWN_HEADER =
  "relative z-10 h-8 opacity-0 transition-opacity duration-120 group-hover/drawn:opacity-100 group-focus-within/drawn:opacity-100 [@media(hover:none)]:opacity-100";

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

export const CodeBlock = memo(function CodeBlock({ language, value, live, actions, drawn }: CodeBlockProps) {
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
    <div dir="ltr" data-code={language} data-source={drawn ? value : undefined} className={`max-w-full ${drawn ? DRAWN_BLOCK : CODE_BLOCK}`}>
      <div data-copy-skip className={`flex items-center justify-between ${drawn ? DRAWN_HEADER : CODE_HEADER}`}>
        <span className="font-mono text-[0.75rem] text-text-secondary">{drawn ? null : language}</span>
        <div className={`flex items-center gap-1 ${drawn ? "bg-surface-canvas" : ""}`}>
        {runShell ? (
          <button
            type="button"
            onClick={(event) => {
              // Only a click by a person puts a command on a prompt.
              if (event.isTrusted) requestPrefill({ command: value, shell: runShell });
            }}
            title={t("runInTerminal")}
            className={HEADER_BUTTON}
          >
            <Icon name="terminal-window" size={14} />
            <span>{t("runInTerminal")}</span>
          </button>
        ) : null}
        {actions}
        <button type="button" onClick={copyCode} className={HEADER_BUTTON}>
          <Icon name={isCopied ? "check" : "copy"} size={14} />
          <span>{isCopied ? t("codeCopied") : t("copyCode")}</span>
        </button>
        </div>
      </div>
      {drawn ? (
        drawn
      ) : live ? (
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

/** A fence still being written. It skips markdown, which would read all of its code again for every new word. */
export function OpenCodeFence({ language, code }: { language: string; code: string }) {
  return (
    <pre>
      <CodeBlock language={fenceLanguage(`language-${language}`)} value={code.replace(/\n$/, "")} live />
    </pre>
  );
}

/** Markdown puts every block of code in a <pre>: fenced with or without a language, or indented.
 * So the <pre> makes the block, and a <code> outside one is inline. */
export function MarkdownPre({ children }: { children?: ReactNode }) {
  const fence = readFence(children);
  // A <pre> written in HTML with markup inside stays as written.
  if (!fence) return <pre>{children}</pre>;
  return <pre>{fence.language === "mermaid" ? <MermaidBlock source={fence.value} /> : <CodeBlock {...fence} />}</pre>;
}

export function MarkdownCode({ children }: { className?: string; children?: ReactNode }) {
  return (
    <code className="bg-surface-raised px-1.5 py-0.5 rounded-xs text-[0.875em] font-mono">
      {children}
    </code>
  );
}
