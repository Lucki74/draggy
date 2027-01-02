import { useContext, useEffect, useMemo, useRef, useState } from "react";
import { Icon } from "../ui";
import { swallowed } from "../logger";
import { neverAllowed } from "../agent/neverAllowed";
import { annotationsFor } from "../tools/registry";
import { readFrameMessage } from "./drawing/frameMessages";
import { ProjectRulesContext } from "./projectRulesContext";
import {
  MAX_WIDGET_SOURCE,
  MAX_WIDGET_HEIGHT,
  isFromFrame,
  readWidgetRequest,
  widgetCaller,
} from "./widget";
import type { WidgetToolResult } from "./widget";

interface AppFrameProps {
  serverId: string;
  html: string;
  t: (key: string) => string;
  /** Runs a tool the widget asked for, on the server the widget came from. */
  onCall?: (
    serverId: string,
    tool: string,
    args: Record<string, unknown>,
  ) => Promise<WidgetToolResult>;
}

/** A widget in a frame that shares nothing with the app or with another widget, and has no network. It may
 * only ask to resize and to run read-only tools on its server that no rule blocks. */
export default function AppFrame({ serverId, html, t, onCall }: AppFrameProps) {
  const frameRef = useRef<HTMLIFrameElement>(null);
  const [source, setSource] = useState<string | null>(null);
  const [height, setHeight] = useState(160);
  /** Why the widget is not there, or no longer runs, as the key of what the user reads. */
  const [note, setNote] = useState<{ html: string; key: string }>();
  const held = useContext(ProjectRulesContext);

  // The markup goes to the main process, which hands back an address to load
  // it from. Nothing about the widget is ever put into this document.
  useEffect(() => {
    let token: string | null = null;
    let dropped = false;

    const api = window.draggy?.widgets;

    const stage = async () => {
      if (html.length > MAX_WIDGET_SOURCE) return setNote({ html, key: "widgetTooLarge" });
      const { buildFramePage } = await import("./framePage");
      const page = buildFramePage(html);
      const staged = await api?.stage(page.html, page.nonce);
      if (dropped) {
        if (staged?.token) void api?.release(staged.token);
        return;
      }
      if (!staged?.success || !staged.url) return setNote({ html, key: staged?.reason === "too large" ? "widgetTooLarge" : "widgetFailed" });

      token = staged.token ?? null;
      setSource(staged.url);
    };
    stage().catch((error: unknown) => {
      swallowed("widgets", "the widget stays out of the chat")(error);
      if (!dropped) setNote({ html, key: "widgetFailed" });
    });

    return () => {
      dropped = true;
      if (token) void api?.release(token);
    };
  }, [html]);

  const call = useMemo(
    () =>
      onCall ??
      widgetCaller(
        serverId,
        async (id, tool, args) => window.draggy?.mcp?.call(id, tool, args),
        annotationsFor,
        async (name, args) => !held || neverAllowed(name, args, held),
      ),
    [serverId, onCall, held],
  );

  useEffect(() => {
    const listen = async (event: MessageEvent) => {
      if (!isFromFrame(event, frameRef.current)) return;
      const trouble = readFrameMessage(event.data);
      // An error of its own is its author's business. What the app stopped is told.
      if (trouble?.type === "trouble" && trouble.isSlow) return setNote({ html, key: "htmlTooSlow" });
      if (trouble?.type === "trouble" && trouble.isRefused) return setNote({ html, key: "htmlTrouble" });

      const request = readWidgetRequest(event.data);
      if (!request) return;

      if (request.type === "resize") {
        setHeight(request.height);
        return;
      }

      if (request.type === "tool") {
        const result = await call(serverId, request.name, request.args);

        // The answer goes back into the frame it came from, and nowhere else:
        // a widget is not a way for a server to write in the conversation.
        frameRef.current?.contentWindow?.postMessage(
          { type: "toolResult", name: request.name, ...result },
          // The frame has no origin to name. The window it goes to is the one that asked.
          "*",
        );
      }
    };

    window.addEventListener("message", listen);
    return () => window.removeEventListener("message", listen);
  }, [serverId, call, html]);

  return (
    <div className="mt-2 overflow-hidden rounded-sm border border-rule">
      <div className="flex items-center gap-2 h-8 border-b border-rule bg-surface-base px-3">
        <Icon name="puzzle-piece" size={14} className="text-text-secondary" />
        <span className="font-mono text-[0.75rem] text-text-secondary">
          {serverId}
        </span>
        <span className="ms-auto text-[0.75rem] text-text-tertiary">
          {t("widgetSandboxed")}
        </span>
      </div>

      {source && (
        <iframe
          ref={frameRef}
          sandbox="allow-scripts"
          src={source}
          title={`${serverId} widget`}
          style={{ height: Math.min(height, MAX_WIDGET_HEIGHT) }}
          className="w-full border-0 bg-surface-base"
        />
      )}
      {note?.html === html && <p className="m-0 px-3 py-2 text-[0.75rem] text-text-secondary">{t(note.key)}</p>}
    </div>
  );
}
