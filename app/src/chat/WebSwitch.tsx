import { useEffect, useState } from "react";
import { Icon } from "../ui/icons/Icon";
import { RAIL_BUTTON } from "./railButton";

/** Length of the switch-on sequence in index.css, ping included. */
export const SWITCH_MS = 500;

export interface WebSwitchProps {
    on: boolean;
    disabled: boolean;
    label: string;
    title: string;
    onToggle: () => void;
}

/** The rail's web access toggle: a lit, filled globe when on, a muted globe struck through when off. */
export function WebSwitch({ on, disabled, label, title, onToggle }: WebSwitchProps) {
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
            disabled={disabled}
            data-testid="web-switch"
            data-on={on || undefined}
            data-fresh={fresh ?? undefined}
            onClick={() => {
                setFresh(on ? "off" : "on");
                onToggle();
            }}
            className={`${RAIL_BUTTON} web-switch relative`}
        >
            <Icon name="globe-simple" size={20} filled={on} />
            <span aria-hidden="true" className="web-switch-pip" />
        </button>
    );
}
