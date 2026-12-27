import { useEffect, useRef, useState } from "react";
import { swallowed } from "../../logger";
import { useTextSize, useThemeKey } from "../useThemeKey";
import { isFromFrame } from "../widget";
import { widgetLooks } from "../widgetLook";
import { readFrameMessage, type Trouble } from "./frameMessages";
import { FRAME, type FrameProps } from "./frames";
import type { PageSetup } from "./pageScript";

/** What a page as tall as its window gets. */
const FIRST_HEIGHT = 320;
/** A page that draws itself late is shown as it is by then. */
const LONGEST_WAIT = 1500;
/** A page that has said nothing by then never will. */
const LONGEST_LOAD = 10_000;
/** The page answers with its next picture. One that cannot is shown all the same. */
const LONGEST_START = 400;

/** Why a page stays without its scripts, as the key of what the user reads. */
export type NoScripts = "htmlScriptsUnread" | "htmlTooLarge" | "htmlScriptsFailed";

interface LiveFrameProps extends FrameProps {
  source: string;
  /** How the page takes the place of its draft, if there was one. Read once. */
  arrival?: PageSetup;
  onTouched: () => void;
  onTrouble: (trouble: Trouble) => void;
  /** The page cannot run. */
  onFail: (reason: NoScripts) => void;
}

/** A page of a reply with its scripts, in a frame of its own: no network, no storage, no way into the app. */
export function LiveFrame({ source, arrival, height, isHidden, onHeight, onShown, onTouched, onTrouble, onFail, t }: LiveFrameProps) {
  const frame = useRef<HTMLIFrameElement>(null);
  const theme = useThemeKey();
  const textSize = useTextSize();
  const [address, setAddress] = useState<string>();
  const [isLaidOut, setIsLaidOut] = useState(false);
  const [setup] = useState(arrival);
  const passwordNote = t("htmlNoPasswords");
  const events = useRef({ onHeight, onShown, onTouched, onTrouble, onFail });
  useEffect(() => {
    events.current = { onHeight, onShown, onTouched, onTrouble, onFail };
  });

  useEffect(() => {
    const widgets = window.draggy!.widgets;
    let token: string | undefined;
    let isGone = false;
    const start = async () => {
      const [{ buildFramePage }, { WIDGET_FONTS }] = await Promise.all([import("../framePage"), import("../widgetFonts")]);
      if (isGone) return;
      const page = buildFramePage(source, { looks: widgetLooks(), fonts: WIDGET_FONTS, passwordNote, arrival: setup });
      if (page.isMissingScripts) return events.current.onFail("htmlScriptsUnread");
      const staged = await widgets.stage(page.html, page.nonce);
      token = staged.token;
      if (isGone) {
        if (token) void widgets.release(token);
      } else if (staged.url) setAddress(staged.url);
      else events.current.onFail(staged.reason === "too large" ? "htmlTooLarge" : "htmlScriptsFailed");
    };
    start().catch((error: unknown) => {
      swallowed("widgets", "the drawing is shown without its scripts")(error);
      if (!isGone) events.current.onFail("htmlScriptsFailed");
    });
    return () => {
      isGone = true;
      if (token) void widgets.release(token);
    };
  }, [source, passwordNote, setup]);

  useEffect(() => {
    let wait: ReturnType<typeof setTimeout> | undefined;
    let phase: "loading" | "starting" | "shown" = "loading";
    const show = () => {
      clearTimeout(wait);
      if (phase === "shown") return;
      phase = "shown";
      events.current.onShown();
    };
    const begin = () => {
      if (phase !== "loading") return;
      phase = "starting";
      clearTimeout(wait);
      if (!setup) return show();
      wait = setTimeout(show, LONGEST_START);
      frame.current?.contentWindow?.postMessage({ type: "go" }, "*");
    };
    const listen = (event: MessageEvent) => {
      const message = isFromFrame(event, frame.current) ? readFrameMessage(event.data) : null;
      switch (message?.type) {
        case "resize":
          events.current.onHeight(message.height);
          setIsLaidOut(true);
          if (!setup) begin();
          else if (phase === "loading") wait ??= setTimeout(begin, LONGEST_WAIT);
          break;
        case "ready":
          begin();
          break;
        case "started":
          if (phase === "starting") show();
          break;
        case "touched":
          events.current.onTouched();
          break;
        case "trouble":
          events.current.onTrouble(message);
      }
    };
    window.addEventListener("message", listen);
    return () => {
      clearTimeout(wait);
      window.removeEventListener("message", listen);
    };
  }, [source, setup]);

  useEffect(() => {
    if (!address || isLaidOut) return;
    const wait = setTimeout(() => events.current.onFail("htmlScriptsFailed"), LONGEST_LOAD);
    return () => clearTimeout(wait);
  }, [address, isLaidOut]);

  useEffect(() => {
    // The frame has no origin to name. The window it goes to is the one of this drawing.
    if (isLaidOut) frame.current?.contentWindow?.postMessage({ type: "looks", looks: widgetLooks() }, "*");
  }, [isLaidOut, theme, textSize]);

  if (!address) return null;
  const isSeen = isLaidOut && !isHidden;
  return (
    <iframe
      ref={frame}
      // Never allow-same-origin: with it the page could reach the app.
      sandbox="allow-scripts"
      src={address}
      title={t("preview")}
      // Nobody may press what they cannot see yet.
      inert={!isSeen}
      className={`${FRAME} ${isSeen ? "" : "opacity-0"} ${setup ? "" : "transition-opacity duration-200 motion-reduce:transition-none"}`}
      style={{ height: height || FIRST_HEIGHT }}
    />
  );
}
