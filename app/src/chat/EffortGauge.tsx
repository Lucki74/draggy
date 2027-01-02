import { useEffect, useEffectEvent, useState, type CSSProperties, type KeyboardEvent } from "react";
import type { AppMode } from "../app/modes";
import { allowedEfforts, EFFORT_ORDER, supportedEfforts } from "../ai/effort";
import { EFFORT_LABELS, effortName } from "../settings/pages";
import type { EffortLevel } from "../types";
import { Icon } from "../ui/icons/Icon";
import { keyLabel } from "../ui/shortcuts";

/** Length of the Ignition sequence; index.css times the cells, the flare and the spark inside it. */
export const IGNITION_MS = 720;
const CAP_NOTE_MS = 6000;
/** The cells, start to end. Off is no cell lit, and so is Auto, which has its own button beside them. */
const CELLS = EFFORT_ORDER.slice(1);
/** Ember tone per cell: the two lowest, High, then Max. */
const TONES = [1, 1, 2, 3];
/** How long a rise keeps its dither and embers on screen. */
export const BURST_MS = 900;
/** Where each ember leaves from, in px off the gauge's middle, and how far it rises. */
const EMBERS = [
    [-6, 12], [5, 16], [-1, 10], [7, 18], [-4, 14], [2, 11], [-7, 17], [4, 13],
] as const;
/** Gauge padding and the width each cell takes, in px, to place embers on the last lit cell. */
const GAUGE_PAD = 6;
const CELL_STEP = 9;
/** How long the chip naming a new level stays up. */
export const LABEL_MS = 2000;

const NOTE =
    "absolute bottom-full start-0 z-30 mb-2 w-56 rounded-sm border border-rule bg-surface-base px-2.5 py-2 text-[0.75rem] leading-5 text-text-secondary shadow-elev-1 float-in";

export interface EffortGaugeProps {
    value: EffortLevel;
    /** The level a turn actually sends; cells above it that did not run get an outline. */
    sent: EffortLevel;
    mode: AppMode;
    allowMaxInChat: boolean;
    /** The level the endpoint runs at when none is asked for, in its own word. */
    endpointDefault?: string | null;
    /** The model was seen thinking without being asked to, so Auto is not off. */
    thinksUnasked?: boolean;
    /** The provider takes tools from this model only with thinking off, so no level is sent. */
    toolsStopThinking?: boolean;
    /** The same, but found out from a refusal: only Auto gives thinking up. Undefined until the model is known. */
    toolsStopAuto?: boolean;
    /** Why the model cannot think. The gauge then shows nothing lit and changes no level. */
    unavailable?: string;
    /** Asks to turn thinking on at a level. Without it an unavailable gauge takes no input at all. */
    onEnableThinking?: (level: EffortLevel) => void;
    onChange: (level: EffortLevel) => void;
    /** Opens the setting that allows Max in Chat. */
    onAllowMax: () => void;
    t: (key: string) => string;
}

interface Drag {
    start: EffortLevel;
    current: EffortLevel;
    moved: boolean;
}

/** A level's place on the slider: Auto is one below Off. */
const indexOf = (level: EffortLevel) => (level === "auto" ? -1 : EFFORT_ORDER.indexOf(level));
/** How many cells a level lights. */
const cellsOf = (level: EffortLevel) => Math.max(0, indexOf(level));

/** How many cells Auto lights faintly: up to the level the endpoint names, or all where a model thinks at its own. */
function autoCells(endpointDefault?: string | null, thinksUnasked?: boolean): number {
    const named = endpointDefault ? supportedEfforts([endpointDefault])?.[0] : undefined;
    if (named) return cellsOf(named);
    return thinksUnasked ? CELLS.length : 0;
}

/** The composer's effort control: cells that fill from the start, Off to Max, beside a button for Auto. */
export function EffortGauge({ value, sent, mode, allowMaxInChat, endpointDefault, thinksUnasked, toolsStopThinking, toolsStopAuto, unavailable, onEnableThinking, onChange, onAllowMax, t }: EffortGaugeProps) {
    const allowed = allowedEfforts(mode, allowMaxInChat);
    const capped = !allowed.includes("max");
    const disabled = Boolean(unavailable);
    const canAsk = disabled && Boolean(onEnableThinking);
    const [drag, setDrag] = useState<Drag | null>(null);
    const [capNote, setCapNote] = useState(false);
    const [toolsNote, setToolsNote] = useState(false);
    const [knownToStop, setKnownToStop] = useState(toolsStopAuto);
    const [announce, setAnnounce] = useState("");
    const [igniting, setIgniting] = useState(false);
    const [ignition, setIgnition] = useState(0);
    const [last, setLast] = useState(value);
    /** Counts level changes while the chip is up, so a second change restarts its time. */
    const [flash, setFlash] = useState(0);
    /** A rise in level: new cells dither in and the top one sheds embers, more the higher it goes. */
    const [burst, setBurst] = useState<{ n: number; from: number; to: number } | null>(null);

    // The note opens by itself only when an answer taught this, so false turned true. Going from undefined to true is
    // an app start or a switch to a model already known for it.
    if (knownToStop !== toolsStopAuto) {
        setKnownToStop(toolsStopAuto);
        setToolsNote(knownToStop === false && toolsStopAuto === true);
    }

    // Ignition plays on a change into Max only, never on the first render with a saved Max.
    if (last !== value) {
        const from = cellsOf(last);
        const to = cellsOf(value);
        setLast(value);
        setFlash((n) => n + 1);
        if (to > from && !disabled) setBurst((b) => ({ n: (b?.n ?? 0) + 1, from, to }));
        else setBurst(null);
        if (value === "max" && !capped && !disabled) {
            setIgniting(true);
            setIgnition((n) => n + 1);
        } else {
            setIgniting(false);
            if (value !== "max") setAnnounce("");
        }
    }

    useEffect(() => {
        if (!ignition) return;
        const timer = window.setTimeout(() => {
            setIgniting(false);
            setAnnounce(t("effortLive").replace("{level}", t(EFFORT_LABELS.max)));
        }, IGNITION_MS);
        return () => window.clearTimeout(timer);
        // t changes identity on every render of some callers; the sequence only restarts on a new ignition.
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [ignition]);

    useEffect(() => {
        if (!flash) return;
        const timer = window.setTimeout(() => setFlash(0), LABEL_MS);
        return () => window.clearTimeout(timer);
    }, [flash]);

    useEffect(() => {
        if (!burst) return;
        const timer = window.setTimeout(() => setBurst(null), BURST_MS);
        return () => window.clearTimeout(timer);
    }, [burst]);

    useEffect(() => {
        if (!capNote) return;
        const timer = window.setTimeout(() => setCapNote(false), CAP_NOTE_MS);
        return () => window.clearTimeout(timer);
    }, [capNote]);

    useEffect(() => {
        if (!toolsNote) return;
        const timer = window.setTimeout(() => setToolsNote(false), CAP_NOTE_MS);
        return () => window.clearTimeout(timer);
    }, [toolsNote]);

    /** The highest allowed level at or under the given one. */
    const clampDown = (level: EffortLevel): EffortLevel => {
        if (level === "auto") return level;
        let at = indexOf(level);
        while (at > 0 && !allowed.includes(EFFORT_ORDER[at])) at--;
        return EFFORT_ORDER[at];
    };

    const commit = (level: EffortLevel) => {
        if (!allowed.includes(level)) {
            if (level === "max" && capped) setCapNote(true);
            return;
        }
        setCapNote(false);
        setToolsNote(Boolean(toolsStopThinking) && level !== "off");
        if (level !== value) onChange(level);
    };

    const finish = useEffectEvent(() => {
        if (!drag) return;
        setDrag(null);
        if (drag.moved && drag.current !== drag.start) {
            commit(clampDown(drag.current));
            if (drag.current === "max" && capped) setCapNote(true);
            return;
        }
        // A click on the lit top cell steps down one; any other click sets the level.
        if (drag.start === value && allowed.includes(value)) commit(EFFORT_ORDER[indexOf(value) - 1]);
        else commit(drag.start);
    });

    useEffect(() => {
        if (!drag) return;
        const up = () => finish();
        const cancel = () => setDrag(null);
        window.addEventListener("pointerup", up);
        window.addEventListener("pointercancel", cancel);
        return () => {
            window.removeEventListener("pointerup", up);
            window.removeEventListener("pointercancel", cancel);
        };
    }, [drag]);

    const step = (offset: number) => {
        let at = indexOf(value) + offset;
        while (at > 0 && at < EFFORT_ORDER.length && !allowed.includes(EFFORT_ORDER[at])) at += offset;
        if (at < 0) {
            commit("auto");
            return;
        }
        if (at >= EFFORT_ORDER.length) {
            if (capped && offset > 0) setCapNote(true);
            return;
        }
        commit(EFFORT_ORDER[at]);
    };

    const onKeyDown = (event: KeyboardEvent) => {
        if (disabled) {
            if (!onEnableThinking || !["Enter", " ", "ArrowUp", "ArrowRight"].includes(event.key)) return;
            event.preventDefault();
            onEnableThinking(value === "off" ? "low" : clampDown(value));
            return;
        }
        // The cells fill from the start, which is on the right in a mirrored layout.
        const right = getComputedStyle(event.currentTarget).direction === "rtl" ? -1 : 1;
        const keys: Record<string, () => void> = {
            ArrowUp: () => step(1),
            ArrowRight: () => step(right),
            PageUp: () => step(1),
            ArrowDown: () => step(-1),
            ArrowLeft: () => step(-right),
            PageDown: () => step(-1),
            Home: () => commit("auto"),
            End: () => commit(allowed[allowed.length - 1]),
            Escape: () => setCapNote(false),
        };
        const run = keys[event.key];
        if (!run) return;
        event.preventDefault();
        run();
    };

    const shown = drag?.moved ? clampDown(drag.current) : value;
    const shownAt = disabled ? 0 : cellsOf(shown);
    const sentAt = cellsOf(sent);
    const autoAt = !disabled && shown === "auto" && !toolsStopThinking && !toolsStopAuto ? autoCells(endpointDefault, thinksUnasked) : 0;
    const label = effortName(t, value, endpointDefault);
    const why = toolsStopThinking ? t("effortStopsWithTools") : t("effortSentAs").replace("{level}", t(EFFORT_LABELS[sent]));
    const sentNote = sent !== value ? ` · ${why}` : "";
    const stops = toolsStopThinking ? value !== "off" : toolsStopAuto === true && value === "auto";
    const toolsWords = stops && !disabled ? t(toolsStopThinking ? "effortStopsWithTools" : "effortAutoStopsWithTools") : "";
    const title = unavailable ?? `${t("effort")}: ${label} (${keyLabel("Mod+Shift+E")})${sentNote}`;

    return (
        <div className="relative flex items-center">
            {shownAt > 0 && (flash > 0 || drag?.moved) && (
                <span
                    aria-hidden="true"
                    data-testid="effort-label"
                    className="effort-label"
                    data-level={shown}
                >
                    {t(EFFORT_LABELS[shown])}
                </span>
            )}
            <div
                role="slider"
                tabIndex={disabled && !canAsk ? -1 : 0}
                aria-label={t("effort")}
                aria-orientation="horizontal"
                aria-valuemin={-1}
                aria-valuemax={EFFORT_ORDER.length - 1}
                aria-valuenow={indexOf(value)}
                aria-valuetext={`${label}${sentNote}`}
                aria-disabled={(disabled && !canAsk) || undefined}
                title={title}
                onKeyDown={onKeyDown}
                data-testid="effort-gauge"
                className={`effort-gauge flex h-8 rounded-[10px] px-1.5 touch-none select-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-text-primary ${
                    disabled && !canAsk ? "cursor-not-allowed" : "cursor-pointer"
                } ${disabled ? "opacity-60" : ""} ${igniting ? "is-igniting" : ""}`}
            >
                {CELLS.map((level, i) => {
                    const at = i + 1;
                    const pickable = allowed.includes(level);
                    const lit = !disabled && pickable && at <= shownAt;
                    const skipped = !disabled && !drag && at > sentAt && at <= indexOf(value);
                    const cellTitle = pickable ? t(EFFORT_LABELS[level]) : `${t(EFFORT_LABELS[level])}: ${t("effortMaxOffInChat")}`;
                    return (
                        <span
                            key={level}
                            data-level={level}
                            title={disabled ? undefined : cellTitle}
                            onPointerDown={(event) => {
                                if (disabled || event.button > 0) return;
                                event.preventDefault();
                                // A touch keeps the pointer on the cell it started on; let the others see it pass.
                                const target = event.currentTarget;
                                if (target.hasPointerCapture?.(event.pointerId)) target.releasePointerCapture(event.pointerId);
                                (target.parentElement as HTMLElement | null)?.focus({ focusVisible: false } as FocusOptions);
                                setDrag({ start: level, current: level, moved: false });
                            }}
                            onClick={() => {
                                // On the click, not the press: the release would land on the dialog's backdrop.
                                if (disabled) onEnableThinking?.(clampDown(level));
                            }}
                            onPointerOver={() => {
                                if (drag && drag.current !== level) setDrag({ ...drag, current: level, moved: true });
                            }}
                            className="flex items-center px-[1.5px]"
                        >
                            <span
                                className="effort-cell"
                                data-level={level}
                                data-tone={TONES[i]}
                                data-lit={lit || undefined}
                                data-auto={(pickable && at <= autoAt) || undefined}
                                data-skipped={skipped || undefined}
                                data-locked={!pickable || undefined}
                                data-fresh={(lit && burst && at > burst.from && at <= burst.to) || undefined}
                                style={{ "--cell": i, "--from": burst?.from ?? 0 } as CSSProperties}
                            />
                        </span>
                    );
                })}
            </div>
            <button
                type="button"
                tabIndex={-1}
                aria-pressed={!disabled && value === "auto"}
                title={effortName(t, "auto", endpointDefault)}
                disabled={disabled}
                onClick={() => commit("auto")}
                data-testid="effort-auto"
                className={`rounded-sm px-1 text-[0.6875rem] leading-4 ${
                    !disabled && value === "auto" ? "text-text-primary" : "text-text-muted enabled:hover:text-text-primary"
                }`}
            >
                {t("effortAuto")}
            </button>
            {toolsWords && (
                <button
                    type="button"
                    aria-label={toolsWords}
                    title={toolsWords}
                    onClick={() => setToolsNote((shown) => !shown)}
                    className="flex text-text-muted hover:text-text-primary"
                >
                    <Icon name="info" size={12} />
                </button>
            )}
            {burst && (
                <span
                    key={burst.n}
                    aria-hidden="true"
                    data-testid="effort-embers"
                    className="gauge-embers"
                    style={{ insetInlineStart: `${GAUGE_PAD + (burst.to - 0.5) * CELL_STEP}px` }}
                >
                    {EMBERS.slice(0, burst.to * 2).map(([x, rise], i) => (
                        <span
                            key={i}
                            className="gauge-ember"
                            data-tone={TONES[burst.to - 1]}
                            style={{ "--i": i, "--x": `${x}px`, "--rise": `${rise}px` } as CSSProperties}
                        />
                    ))}
                </span>
            )}
            {toolsNote && toolsWords && (
                <div role="status" className={NOTE}>
                    {toolsWords}
                </div>
            )}
            {capNote && (
                <div role="status" className={NOTE}>
                    {t("effortMaxOffInChat")}{" "}
                    <button
                        type="button"
                        onClick={() => {
                            setCapNote(false);
                            onAllowMax();
                        }}
                        className="text-text-primary underline underline-offset-2 decoration-rule-strong hover:decoration-current"
                    >
                        {t("effortAllowInSettings")}
                    </button>
                </div>
            )}
            <p aria-live="polite" className="sr-only">
                {announce}
            </p>
        </div>
    );
}
