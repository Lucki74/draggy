import { useEffect, useEffectEvent, useState, type CSSProperties, type KeyboardEvent } from "react";
import type { AppMode } from "../app/modes";
import { allowedEfforts, EFFORT_ORDER } from "../ai/effort";
import { EFFORT_LABELS } from "../settings/pages";
import type { EffortLevel } from "../types";
import { keyLabel } from "../ui/shortcuts";

/** Length of the Ignition sequence; index.css times the cells, the flare and the spark inside it. */
export const IGNITION_MS = 720;
const CAP_NOTE_MS = 6000;
/** The five cells, bottom to top. Off is no cell lit. */
const CELLS = EFFORT_ORDER.slice(1);
/** Ember tone per cell: the two lowest, the two middle, then Max. */
const TONES = [1, 1, 2, 2, 3];
/** How long a rise keeps its dither and embers on screen. */
export const BURST_MS = 900;
/** Where each ember leaves from, in px off the gauge's middle, and how far it rises. */
const EMBERS = [
    [-6, 12], [5, 16], [-1, 10], [7, 18], [-4, 14], [2, 11], [-7, 17], [4, 13],
] as const;
/** Gauge padding and the height each cell takes, in px, to place embers on the top lit cell. */
const GAUGE_PAD = 6;
const CELL_STEP = 9;

export interface EffortGaugeProps {
    value: EffortLevel;
    /** The level a turn actually sends; cells above it that did not run get an outline. */
    sent: EffortLevel;
    mode: AppMode;
    allowMaxInChat: boolean;
    generating: boolean;
    /** Why the model cannot think. The gauge then shows nothing lit and takes no input. */
    unavailable?: string;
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

const indexOf = (level: EffortLevel) => EFFORT_ORDER.indexOf(level);

/** The rail's effort control: five cells that fill from the bottom, Off to Max. */
export function EffortGauge({ value, sent, mode, allowMaxInChat, generating, unavailable, onChange, onAllowMax, t }: EffortGaugeProps) {
    const allowed = allowedEfforts(mode, allowMaxInChat);
    const capped = !allowed.includes("max");
    const disabled = Boolean(unavailable);
    const [drag, setDrag] = useState<Drag | null>(null);
    const [capNote, setCapNote] = useState(false);
    const [announce, setAnnounce] = useState("");
    const [igniting, setIgniting] = useState(false);
    const [ignition, setIgnition] = useState(0);
    const [last, setLast] = useState(value);
    const [peek, setPeek] = useState({ hover: false, focus: false });
    /** A rise in level: new cells dither in and the top one sheds embers, more the higher it goes. */
    const [burst, setBurst] = useState<{ n: number; from: number; to: number } | null>(null);

    // Ignition plays on a change into Max only, never on the first render with a saved Max.
    if (last !== value) {
        const from = indexOf(last);
        const to = indexOf(value);
        setLast(value);
        if (to > from && !generating && !disabled) setBurst((b) => ({ n: (b?.n ?? 0) + 1, from, to }));
        else setBurst(null);
        if (value === "max" && !capped && !generating && !disabled) {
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
        if (!burst) return;
        const timer = window.setTimeout(() => setBurst(null), BURST_MS);
        return () => window.clearTimeout(timer);
    }, [burst]);

    useEffect(() => {
        if (!capNote) return;
        const timer = window.setTimeout(() => setCapNote(false), CAP_NOTE_MS);
        return () => window.clearTimeout(timer);
    }, [capNote]);

    /** The highest allowed level at or under the given one. */
    const clampDown = (level: EffortLevel) => {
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
        if (at < 0) return;
        if (at >= EFFORT_ORDER.length) {
            if (capped && offset > 0) setCapNote(true);
            return;
        }
        commit(EFFORT_ORDER[at]);
    };

    const onKeyDown = (event: KeyboardEvent) => {
        if (disabled) return;
        const keys: Record<string, () => void> = {
            ArrowUp: () => step(1),
            ArrowRight: () => step(1),
            PageUp: () => step(1),
            ArrowDown: () => step(-1),
            ArrowLeft: () => step(-1),
            PageDown: () => step(-1),
            Home: () => commit("off"),
            End: () => commit(allowed[allowed.length - 1]),
            Escape: () => setCapNote(false),
        };
        const run = keys[event.key];
        if (!run) return;
        event.preventDefault();
        run();
    };

    const shown = drag?.moved ? clampDown(drag.current) : value;
    const shownAt = disabled ? 0 : indexOf(shown);
    const sentAt = indexOf(sent);
    const label = t(EFFORT_LABELS[value]);
    const sentNote = sent !== value ? ` · ${t("effortSentAs").replace("{level}", t(EFFORT_LABELS[sent]))}` : "";
    const flyout = !disabled && !capNote && (peek.hover || peek.focus || Boolean(drag));

    return (
        <div
            className="relative"
            onPointerEnter={() => setPeek((p) => ({ ...p, hover: true }))}
            onPointerLeave={() => setPeek((p) => ({ ...p, hover: false }))}
            onFocus={() => setPeek((p) => ({ ...p, focus: true }))}
            onBlur={() => setPeek((p) => ({ ...p, focus: false }))}
        >
            <div
                role="slider"
                tabIndex={disabled ? -1 : 0}
                aria-label={t("effort")}
                aria-orientation="vertical"
                aria-valuemin={0}
                aria-valuemax={EFFORT_ORDER.length - 1}
                aria-valuenow={indexOf(value)}
                aria-valuetext={`${label}${sentNote}`}
                aria-disabled={disabled || undefined}
                title={unavailable}
                onKeyDown={onKeyDown}
                data-testid="effort-gauge"
                className={`effort-gauge flex flex-col-reverse items-center rounded-[10px] px-[7px] py-1.5 touch-none select-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-text-primary ${
                    disabled ? "cursor-not-allowed opacity-60" : "cursor-pointer"
                } ${igniting ? "is-igniting" : ""}`}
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
                            title={disabled || pickable ? undefined : cellTitle}
                            onPointerDown={(event) => {
                                if (disabled || event.button > 0) return;
                                event.preventDefault();
                                // A touch keeps the pointer on the cell it started on; let the others see it pass.
                                const target = event.currentTarget;
                                if (target.hasPointerCapture?.(event.pointerId)) target.releasePointerCapture(event.pointerId);
                                (target.parentElement as HTMLElement | null)?.focus();
                                setDrag({ start: level, current: level, moved: false });
                            }}
                            onPointerOver={() => {
                                if (drag && drag.current !== level) setDrag({ ...drag, current: level, moved: true });
                            }}
                            className="flex py-[1.5px]"
                        >
                            <span
                                className="effort-cell"
                                data-level={level}
                                data-tone={TONES[i]}
                                data-lit={lit || undefined}
                                data-skipped={skipped || undefined}
                                data-locked={!pickable || undefined}
                                data-fresh={(lit && burst && at > burst.from && at <= burst.to) || undefined}
                                style={{ "--cell": i, "--from": burst?.from ?? 0 } as CSSProperties}
                            />
                        </span>
                    );
                })}
            </div>
            {burst && (
                <span
                    key={burst.n}
                    aria-hidden="true"
                    data-testid="effort-embers"
                    className="gauge-embers"
                    style={{ bottom: `${GAUGE_PAD + burst.to * CELL_STEP - 2}px` }}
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
            {flyout && (
                <div
                    aria-hidden="true"
                    data-testid="effort-flyout"
                    className="absolute bottom-0 start-full z-30 ms-2 min-w-36 rounded-sm border border-rule bg-surface-base py-1 text-[0.75rem] shadow-elev-1 float-in"
                >
                    <p className="px-2.5 pb-1 pt-0.5 text-[0.6875rem] text-text-tertiary">{t("effort")}</p>
                    {[...EFFORT_ORDER].reverse().map((level) => {
                        const pickable = allowed.includes(level);
                        const current = level === shown;
                        return (
                            <button
                                key={level}
                                type="button"
                                tabIndex={-1}
                                data-level={level}
                                onPointerDown={(event) => event.preventDefault()}
                                onClick={() => commit(level)}
                                className={`flex w-full items-center justify-between gap-3 px-2.5 py-1 text-start transition-colors duration-120 hover:bg-surface-tint ${
                                    current ? "font-medium text-ember-2" : pickable ? "text-text-secondary" : "text-text-tertiary"
                                }`}
                            >
                                <span>{t(EFFORT_LABELS[level])}</span>
                                {current && <span aria-hidden="true">←</span>}
                                {!pickable && <span className="text-[0.6875rem]">{t("effortMaxOffInChat")}</span>}
                            </button>
                        );
                    })}
                    {sentNote && <p className="px-2.5 pt-1 text-[0.6875rem] text-text-tertiary">{sentNote.replace(" · ", "")}</p>}
                    <p className="mt-1 border-t border-rule px-2.5 pt-1.5 pb-0.5 text-[0.6875rem] text-text-tertiary">{keyLabel("Mod+Shift+E")}</p>
                </div>
            )}
            {capNote && (
                <div
                    role="status"
                    className="absolute bottom-0 start-full z-30 ms-3 w-56 rounded-sm border border-rule bg-surface-base px-2.5 py-2 text-[0.75rem] leading-5 text-text-secondary shadow-elev-1 float-in"
                >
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
