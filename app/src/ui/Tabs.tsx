import { moveAlongTabs } from "./tabKeys";

export interface TabsProps<T extends string> {
    tabs: { id: T; label: string }[];
    value: T;
    onChange: (value: T) => void;
    label: string;
    /** The id of the panel the tabs control, so a screen reader can move from tab to content. */
    panelId?: string;
    className?: string;
}

/** Tabs for switching between views of one screen: an underline under the chosen one. Arrow keys
 * move along the row and pick as they go; Home and End jump to the ends. */
export function Tabs<T extends string>({ tabs, value, onChange, label, panelId, className = "" }: TabsProps<T>) {
    return (
        <div role="tablist" aria-label={label} className={`flex gap-5 shadow-[inset_0_-1px_0_var(--rule)] ${className}`}>
            {tabs.map((tab, index) => {
                const selected = tab.id === value;
                return (
                    <button
                        key={tab.id}
                        type="button"
                        role="tab"
                        aria-selected={selected}
                        aria-controls={panelId}
                        tabIndex={selected ? 0 : -1}
                        onClick={() => onChange(tab.id)}
                        onKeyDown={(event) => moveAlongTabs(event, index, tabs.length, (next) => onChange(tabs[next].id))}
                        className={`-mb-px border-b-2 pb-2 pt-1 text-[0.8125rem] font-medium outline-none transition-colors focus-visible:rounded-xs focus-visible:ring-2 focus-visible:ring-focus ${
                            selected
                                ? "border-text-primary text-text-primary"
                                : "border-transparent text-text-secondary hover:text-text-primary"
                        }`}
                    >
                        {tab.label}
                    </button>
                );
            })}
        </div>
    );
}
