import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent as ReactPointerEvent } from "react";
import { allowedEfforts, EFFORT_ORDER, supportedEfforts } from "../ai/effort";
import { EFFORT_LABELS, effortName } from "../settings/pages";
import { AUTO } from "./effortStory";
import type { AppMode } from "../app/modes";
import type { EffortLevel } from "../types";
import { keyLabel } from "../ui/shortcuts";

const NOTE_MS = 6000;
const TOP = EFFORT_ORDER.length - 1;

export interface EffortControlProps {
    value: EffortLevel;
    /** The level a turn really sends. */
    sent: EffortLevel;
    mode: AppMode;
    allowMaxInChat: boolean;
    /** The level the endpoint runs at when none is asked for, in its own word. */
    endpointDefault?: string | null;
    /** The provider takes tools from this model only with thinking off, so no level is sent. */
    toolsStopThinking?: boolean;
    /** The same, but found out from a refusal: only Auto gives thinking up. Undefined until the model is known. */
    toolsStopAuto?: boolean;
    /** Why the model can't think. The control then shows Off and changes no level. */
    unavailable?: string;
    /** Asks to turn thinking on at a level. Without it, a control that is unavailable takes no input at all. */
    onEnableThinking?: (level: EffortLevel) => void;
    onChange: (level: EffortLevel) => void;
    /** Opens the setting that allows Max in Chat. */
    /** Opens the setting that allows Max in Chat, where there are settings to open. */
    onAllowMax?: () => void;
    t: (key: string) => string;
    /** The row is narrow: less room round the figure. */
    tight: boolean;
    /** The level that is already on was picked once more: show its scene again. */
    onAgain?: () => void;
    /** A reply is being written. */
    busy?: boolean;
    /** The scene of a level plays in the box: the small figure waits until it is over. */
    calm?: boolean;
    /** The selector opened or closed. */
    onMenu?: (open: boolean) => void;
}

/** A level's place on the slider: Auto is one below Off. */
export const placeOf = (level: EffortLevel) => (level === "auto" ? AUTO : EFFORT_ORDER.indexOf(level));
export const levelAt = (place: number): EffortLevel => (place < 0 ? "auto" : EFFORT_ORDER[Math.min(TOP, Math.round(place))]);

/** The level Auto is known to come to for this model: Off where its provider takes no thinking beside tools, else the one its
 * endpoint names. Null where nobody says, also for a model that was seen thinking: then the robot dragon picks any. */
export function autoLevel({ endpointDefault, toolsStopThinking, toolsStopAuto }: Pick<EffortControlProps, "endpointDefault" | "toolsStopThinking" | "toolsStopAuto">): number | null {
    if (toolsStopThinking || toolsStopAuto) return 0;
    const named = endpointDefault ? supportedEfforts([endpointDefault])?.[0] : undefined;
    return named ? placeOf(named) : null;
}

/** Which levels can be had, the keys, the notes on a locked Max and on tools, and what a screen reader hears. */
export function useEffortLevel({ value, sent, mode, allowMaxInChat, endpointDefault, toolsStopThinking, toolsStopAuto, unavailable, onEnableThinking, onChange, t }: EffortControlProps) {
    const allowed = allowedEfforts(mode, allowMaxInChat);
    const disabled = Boolean(unavailable);
    const canAsk = disabled && Boolean(onEnableThinking);
    const [capNote, setCapNote] = useState(false);
    const [toolsNote, setToolsNote] = useState(false);
    const [knownToStop, setKnownToStop] = useState(toolsStopAuto);
    const index = placeOf(value);
    const top = placeOf(allowed[allowed.length - 1]);

    // The note opens by itself only when an answer taught this, so false turned true. Going from undefined to true is
    // an app start or a switch to a model already known for it.
    if (knownToStop !== toolsStopAuto) {
        setKnownToStop(toolsStopAuto);
        setToolsNote(knownToStop === false && toolsStopAuto === true);
    }

    useEffect(() => {
        if (!capNote) return;
        const timer = window.setTimeout(() => setCapNote(false), NOTE_MS);
        return () => window.clearTimeout(timer);
    }, [capNote]);
    useEffect(() => {
        if (!toolsNote) return;
        const timer = window.setTimeout(() => setToolsNote(false), NOTE_MS);
        return () => window.clearTimeout(timer);
    }, [toolsNote]);

    const pick = (level: EffortLevel) => {
        const locked = !allowed.includes(level);
        setCapNote(locked);
        setToolsNote(Boolean(toolsStopThinking) && level !== "off" && !locked);
        const next = locked ? levelAt(top) : level;
        if (next !== value) onChange(next);
    };
    const step = (by: number) => pick(levelAt(index + by));
    const ask = () => onEnableThinking?.(value === "off" ? "low" : levelAt(Math.min(index, top)));

    const onKeyDown = (event: KeyboardEvent) => {
        // The levels run from the start, which is on the right in a mirrored layout.
        const right = getComputedStyle(event.currentTarget).direction === "rtl" ? -1 : 1;
        const keys: Record<string, () => void> = disabled
            ? { Enter: ask, " ": ask, ArrowUp: ask, ArrowRight: ask }
            : {
                  ArrowUp: () => step(1),
                  ArrowRight: () => step(right),
                  PageUp: () => step(1),
                  ArrowDown: () => step(-1),
                  ArrowLeft: () => step(-right),
                  PageDown: () => step(-1),
                  Home: () => pick("auto"),
                  End: () => pick(allowed[allowed.length - 1]),
                  Escape: () => setCapNote(false),
              };
        if (!keys[event.key]) return;
        event.preventDefault();
        keys[event.key]();
    };

    const name = (level: EffortLevel) => t(EFFORT_LABELS[level]);
    const label = effortName(t, value, endpointDefault);
    const why = toolsStopThinking ? t("effortStopsWithTools") : t("effortSentAs").replace("{level}", name(sent));
    const sentNote = sent !== value ? ` · ${why}` : "";
    const stops = toolsStopThinking ? value !== "off" : toolsStopAuto === true && value === "auto";
    return {
        disabled, canAsk, top, capNote, setCapNote, toolsNote, setToolsNote, pick, ask, name,
        /** Why this model does not think now that it has tools, or nothing. */
        toolsWords: stops && !disabled ? t(toolsStopThinking ? "effortStopsWithTools" : "effortAutoStopsWithTools") : "",
        /** The level drawn: a model that can't think shows Off. */
        shown: disabled ? ("off" as EffortLevel) : value,
        slider: {
            role: "slider",
            tabIndex: disabled && !canAsk ? -1 : 0,
            "aria-label": t("effort"),
            "aria-orientation": "horizontal" as const,
            "aria-valuemin": -1,
            "aria-valuemax": TOP,
            "aria-valuenow": index,
            "aria-valuetext": `${label}${sentNote}`,
            "aria-disabled": (disabled && !canAsk) || undefined,
            title: unavailable ?? `${t("effort")}: ${label} (${keyLabel("Mod+Shift+E")})${sentNote}`,
            "data-testid": "effort-gauge",
            onKeyDown,
        },
    };
}

interface DragEvents {
    onStart?: (event: PointerEvent, target: HTMLElement) => void;
    /** Every move past the first few px. */
    onMove?: (event: PointerEvent) => void;
    onEnd: (event: PointerEvent, cancelled: boolean) => void;
}

/** One pointer from press to release, followed on the window so it may leave the control. */
export function useDrag(events: DragEvents) {
    const latest = useRef(events);
    useEffect(() => {
        latest.current = events;
    });
    const stop = useRef<(() => void) | null>(null);
    useEffect(() => () => stop.current?.(), []);

    return (event: ReactPointerEvent<HTMLElement>) => {
        if (event.button > 0 || stop.current) return;
        event.preventDefault();
        const el = event.currentTarget;
        el.focus({ focusVisible: false } as FocusOptions);
        const id = event.pointerId;
        const from = { x: event.clientX, y: event.clientY };
        let moved = false;
        const move = (next: PointerEvent) => {
            if (next.pointerId !== id) return;
            moved ||= Math.hypot(next.clientX - from.x, next.clientY - from.y) > 4;
            if (moved) latest.current.onMove?.(next);
        };
        const end = (last: PointerEvent) => {
            if (last.pointerId !== id) return;
            stop.current?.();
            latest.current.onEnd(last, last.type === "pointercancel");
        };
        window.addEventListener("pointermove", move);
        window.addEventListener("pointerup", end);
        window.addEventListener("pointercancel", end);
        stop.current = () => {
            stop.current = null;
            window.removeEventListener("pointermove", move);
            window.removeEventListener("pointerup", end);
            window.removeEventListener("pointercancel", end);
        };
        latest.current.onStart?.(event.nativeEvent, el);
    };
}
