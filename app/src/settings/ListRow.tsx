import { useId, useState, type ReactNode } from "react";
import { Icon, Menu } from "../ui";
import { Toggle } from "./Controls";
import { fill } from "../onboarding/text";

export interface RowAction {
  id: string;
  label: string;
  onSelect: () => void;
  /** Stands last, in the colour of a warning. */
  danger?: boolean;
  disabled?: boolean;
  /** It shows something below the row, or hides it again. */
  toggle?: boolean;
  checked?: boolean;
}

interface ListRowProps {
  title: string;
  /** What a screen reader calls it, where another row can have the same title. */
  name?: string;
  /** A command rather than a name: set in the code font. */
  code?: boolean;
  leading?: ReactNode;
  /** Small marks right after the title. */
  beside?: ReactNode;
  /** The quiet lines under the title. */
  children: ReactNode;
  toggle?: { label: string; checked: boolean; disabled?: boolean; onChange: (on: boolean) => void };
  /** They wait behind "…" at the row's end. */
  actions: RowAction[];
  /** More about it. A row that has this opens on its title. */
  details?: ReactNode;
  t: (key: string) => string;
}

/** One thing in a list of the user's own: what it is at the start, its switch and actions in the same place on every row. */
export function ListRow({ title, name = title, code, leading, beside, children, toggle, actions, details, t }: ListRowProps) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const ordered = [...actions].sort((a, b) => Number(a.danger ?? false) - Number(b.danger ?? false));
  const off = toggle && !toggle.checked;

  const heading = (
    <span className={`flex min-w-0 items-center gap-2 text-[0.875rem] leading-5 ${off ? "text-text-secondary" : "text-text-primary"}`}>
      <span className={`min-w-0 break-words ${code ? "font-mono text-[0.8125rem]" : ""}`}>{title}</span>
      {beside}
      {details && (
        <Icon
          name="caret-down"
          size={12}
          className={`flex-shrink-0 text-text-tertiary motion-safe:transition-transform ${open ? "rotate-180" : ""}`}
        />
      )}
    </span>
  );

  return (
    <div data-setting={title} className="px-[var(--row-inset,1rem)] py-3">
      <div className="flex items-center gap-3">
        {leading}
        <div className="min-w-0 flex-1">
          {details ? (
            <button
              type="button"
              onClick={() => setOpen((current) => !current)}
              aria-expanded={open}
              aria-controls={open ? id : undefined}
              aria-label={fill(t("showModelDetails"), { model: name })}
              className="-mx-1 flex max-w-full rounded-sm px-1 text-start outline-none focus-visible:ring-2 focus-visible:ring-focus"
            >
              {heading}
            </button>
          ) : (
            heading
          )}
          <div className="mt-0.5 text-[0.75rem] leading-4 text-text-secondary">{children}</div>
        </div>
        {toggle && <Toggle {...toggle} label={`${toggle.label}: ${name}`} />}
        <Menu
          label={`${t("more")}: ${name}`}
          align="end"
          fitWindow
          items={ordered.flatMap((action, index) => [
            ...(action.danger && index > 0 ? [{ type: "separator" as const, id: "before-danger" }] : []),
            action,
          ])}
          trigger={(props) => (
            <button
              {...props}
              type="button"
              aria-label={`${t("more")}: ${name}`}
              title={t("more")}
              className="grid size-8 flex-shrink-0 place-items-center rounded-sm text-text-secondary outline-none transition-colors hover:bg-surface-raised hover:text-text-primary focus-visible:ring-2 focus-visible:ring-focus aria-expanded:bg-surface-raised"
            >
              <Icon name="dots-three" size={20} />
            </button>
          )}
        />
      </div>
      {open && (
        <div id={id} className="mt-3">
          {details}
        </div>
      )}
    </div>
  );
}
