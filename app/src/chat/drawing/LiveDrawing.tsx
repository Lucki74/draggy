import { useEffect, useRef, useState } from "react";
import { HEADER_BUTTON } from "../CodeBlock";
import { restoreToComposer } from "../mentions";
import { useTextSize, useThemeKey } from "../useThemeKey";
import { isFromFrame } from "../widget";
import { widgetLooks } from "../widgetLook";
import { DrawingBox } from "./DrawingBox";
import { heightOf, rememberHeight } from "./heights";
import { readFrameMessage, type Trouble } from "./frameMessages";
import { swallowed } from "../../logger";

/** A game or a form is not cut as early as a picture. */
const MAX_HEIGHT = 640;
/** What a page as tall as its window gets. */
const FIRST_HEIGHT = 320;

/** Why a page stays without its scripts, as the key of what the user reads. */
export type NoScripts = "htmlScriptsUnread" | "htmlTooLarge" | "htmlScriptsFailed";

interface LiveDrawingProps {
  source: string;
  t: (key: string) => string;
  /** The page cannot run. */
  onFail: (reason: NoScripts) => void;
}

/** A page of a reply with its scripts, in a frame of its own: no network, no storage, no way into the app. */
export function LiveDrawing({ source, t, onFail }: LiveDrawingProps) {
  const frame = useRef<HTMLIFrameElement>(null);
  const theme = useThemeKey();
  const textSize = useTextSize();
  const [address, setAddress] = useState<string>();
  const [height, setHeight] = useState(() => heightOf(source));
  const [trouble, setTrouble] = useState<Trouble>();
  const passwordNote = t("htmlNoPasswords");

  useEffect(() => {
    const widgets = window.draggy!.widgets;
    let token: string | undefined;
    let isGone = false;
    const start = async () => {
      const [{ buildFramePage }, { WIDGET_FONTS }] = await Promise.all([import("../framePage"), import("../widgetFonts")]);
      if (isGone) return;
      const page = buildFramePage(source, { looks: widgetLooks(), fonts: WIDGET_FONTS, passwordNote });
      if (page.isMissingScripts) return onFail("htmlScriptsUnread");
      const staged = await widgets.stage(page.html, page.nonce);
      token = staged.token;
      if (isGone) {
        if (token) void widgets.release(token);
      } else if (staged.url) setAddress(staged.url);
      else onFail(staged.reason === "too large" ? "htmlTooLarge" : "htmlScriptsFailed");
    };
    start().catch((error: unknown) => {
      swallowed("widgets", "the drawing is shown without its scripts")(error);
      if (!isGone) onFail("htmlScriptsFailed");
    });
    return () => {
      isGone = true;
      if (token) void widgets.release(token);
    };
  }, [source, passwordNote, onFail]);

  useEffect(() => {
    const listen = (event: MessageEvent) => {
      const message = isFromFrame(event, frame.current) ? readFrameMessage(event.data) : null;
      if (message?.type === "trouble") setTrouble(message);
      if (message?.type !== "resize") return;
      rememberHeight(source, message.height);
      setHeight(message.height);
    };
    window.addEventListener("message", listen);
    return () => window.removeEventListener("message", listen);
  }, [source]);

  const isDrawn = height !== undefined;
  useEffect(() => {
    // The frame has no origin to name. The window it goes to is the one of this drawing.
    if (isDrawn) frame.current?.contentWindow?.postMessage({ type: "looks", looks: widgetLooks() }, "*");
  }, [isDrawn, theme, textSize]);

  // Ahead of what is being typed. The error is the page's own text, which replace() must not read as a pattern.
  const fix = () => restoreToComposer(t("htmlFixRequest").replace("{error}", () => (trouble?.isSlow ? t("htmlTooSlow") : (trouble?.text ?? ""))));

  return (
    <DrawingBox
      height={height ?? 0}
      limit={MAX_HEIGHT}
      t={t}
      note={
        trouble ? (
          <>
            {t(trouble.isSlow ? "htmlTooSlow" : "htmlTrouble")}
            <button type="button" onClick={fix} className={HEADER_BUTTON}>
              {t("htmlFixIt")}
            </button>
          </>
        ) : null
      }
    >
      {(full) =>
        address ? (
          <iframe
            ref={frame}
            // Never allow-same-origin: with it the page could reach the app.
            sandbox="allow-scripts"
            src={address}
            title={t("preview")}
            className={`absolute inset-x-0 top-0 w-full border-0 transition-opacity duration-200 motion-reduce:transition-none ${isDrawn ? "" : "opacity-0"}`}
            style={{ height: full || FIRST_HEIGHT }}
          />
        ) : null
      }
    </DrawingBox>
  );
}
