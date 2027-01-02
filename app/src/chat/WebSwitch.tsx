import { useEffect, useState } from "react";
import { Icon } from "../ui/icons/Icon";
import { TOOL_BUTTON } from "./toolButton";

/** Length of the switch-on sequence in index.css, ping included. */
export const SWITCH_MS = 500;

export interface WebSwitchProps {
    on: boolean;
    /** The model was detected without tools: the switch looks off, and a click asks before turning it on. */
    unavailable: boolean;
    label: string;
    title: string;
    onToggle: () => void;
}

/** The composer's web access toggle: a lit, filled globe when on, a muted globe struck through when off. */
export function WebSwitch({ on, unavailable, label, title, onToggle }: WebSwitchProps) {
    // Set by a click only, so a saved state never plays the switch animation on load.
    const [fresh, setFresh] = useState<"on" | "off" | null>(null);
    useEffect(() => {
        if (!fresh) return;
        const timer = window.setTimeout(() => setFresh(null), SWITCH_MS);
        return () => window.clearTimeout(timer);
    }, [fresh, on]);
    return (
        <button
            type="button"
            aria-label={label}
            aria-pressed={on}
            title={title}
            data-testid="web-switch"
            data-on={on || undefined}
            data-fresh={fresh ?? undefined}
            onClick={() => {
                if (!unavailable) setFresh(on ? "off" : "on");
                onToggle();
            }}
            className={`${TOOL_BUTTON} web-switch relative ${unavailable ? "opacity-40" : ""}`}
        >
            <Icon name="globe-simple" size={20} filled={on} />
            <span aria-hidden="true" className="web-switch-pip" />
        </button>
    );
}
