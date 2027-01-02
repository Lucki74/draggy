import { memo, type ReactNode } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import { PLAIN_COMPONENTS, REHYPE_PLUGINS, REPLY_REMARK_PLUGINS } from "./markdown";

/** How much source text stays parsed, in characters. */
const CACHE_MAX_CHARS = 500_000;

interface Parsed {
  components: Components | undefined;
  tree: ReactNode;
}

/** Parsed texts, the one unused for longest first. Texts that differ only in their components take turns under one key. */
const cache = new Map<string, Parsed>();
let cachedChars = 0;

function parsed(source: string, components: Components | undefined): ReactNode {
  const held = cache.get(source);
  if (held) {
    cache.delete(source);
    cachedChars -= source.length;
  }
  const entry =
    held && held.components === components
      ? held
      : {
          components,
          // Called rather than rendered: it has no hooks, and this keeps what it returns.
          tree: ReactMarkdown({ children: source, components, remarkPlugins: REPLY_REMARK_PLUGINS, rehypePlugins: REHYPE_PLUGINS }),
        };
  cache.set(source, entry);
  cachedChars += source.length;
  for (const oldest of cache.keys()) {
    if (cachedChars <= CACHE_MAX_CHARS || oldest === source) break;
    cache.delete(oldest);
    cachedChars -= oldest.length;
  }
  return entry.tree;
}

/** Markdown that will not change any more, parsed once however often its row is built again. */
export const SettledMarkdown = memo(function SettledMarkdown({ source, components = PLAIN_COMPONENTS }: { source: string; components?: Components }) {
  return parsed(source, components);
});
