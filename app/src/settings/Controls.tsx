import { createContext, useContext, useId, useLayoutEffect, useRef, useState } from "react";
import Logo from "../Logo";
import { ProviderIcon } from "../providers/ProviderIcon";
import { ModelIcon } from "../providers/ModelIcon";
import { Button as UiButton } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { FLOAT_CLASSES, useDismiss } from "../ui/float";
import { Icon } from "../ui/icons/Icon";
import { SegmentedControl } from "../ui/SegmentedControl";
import { isTab } from "../ui/shortcuts";

/** The pieces every settings page is built from: a page, grouped cards of rows, and the controls
 * that sit in a row. `data-setting` is the name search looks for when it takes someone to a setting. */

export function Page({
  title,
  description,
  children,
}: {
  title: string;
  description?: string;
  children: React.ReactNode;
}) {
  return (
    <div className="space-y-8 pb-12">
      <header>
        <h2 className="text-[1.375rem] font-semibold leading-8 text-text-primary">{title}</h2>
        {description && <p className="mt-1 max-w-[80ch] text-[0.875rem] leading-5 text-text-secondary">{description}</p>}
      </header>
      {children}
    </div>
  );
}

/** True inside a card, where a row's control sits at the right edge. */
const Boxed = createContext(false);

/** Related rows under an optional heading, flat on the page with hairlines between them.
 * `boxed` draws the card the setup screens use. Rows read their side padding from `--row-inset`. */
export function Group({
  title,
  description,
  danger,
  boxed,
  children,
}: {
  title?: string;
  description?: string;
  danger?: boolean;
  boxed?: boolean;
  children: React.ReactNode;
}) {
  return (
    <section data-setting={title} className="space-y-2">
      {(title || description) && (
        <div>
          {title && (
            <h3 className={`text-[0.8125rem] font-medium leading-5 ${danger ? "text-danger" : "text-text-secondary"}`}>{title}</h3>
          )}
          {description && <p className="mt-0.5 max-w-[80ch] text-[0.75rem] leading-4 text-text-tertiary">{description}</p>}
        </div>
      )}
      <div
        className={`divide-y divide-rule ${
          boxed
            ? "rounded-md bg-surface-base shadow-[0_0_0_1px_var(--rule-strong)]"
            : `border-t [--row-inset:0px] ${danger ? "border-danger/40" : "border-rule"}`
        }`}
      >
        <Boxed.Provider value={Boolean(boxed)}>{children}</Boxed.Provider>
      </div>
    </section>
  );
}

/** The one look for a text field in a row, so every box is the same size. */
export const FIELD =
  "h-8 w-full sm:w-60 rounded-sm bg-surface-base px-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus";
/** Same, sized for a short number. */
export const NUMBER_FIELD =
  "h-8 w-20 rounded-sm bg-surface-base px-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus tabular-nums";

/** Gives the control in a row the id its label points at, so clicking the label toggles it. */
const RowLabelId = createContext<string | undefined>(undefined);

/** One setting. Flat rows put the control right after the label with the description under both. */
export function Row({
  label,
  description,
  icon,
  children,
}: {
  label: string;
  description?: React.ReactNode;
  /** A status icon before the label, level with its first line. */
  icon?: React.ReactNode;
  children?: React.ReactNode;
}) {
  const labelId = useId();
  const boxed = useContext(Boxed);
  const name = (
    <label htmlFor={labelId} className="block cursor-pointer select-none text-[0.875rem] leading-5 text-text-primary">
      {label}
    </label>
  );
  const about = description && <div className="mt-0.5 max-w-[80ch] text-[0.8125rem] leading-5 text-text-secondary">{description}</div>;
  return (
    <RowLabelId.Provider value={labelId}>
      {boxed ? (
        <div data-setting={label} className="flex flex-col gap-3 px-4 py-3 sm:min-h-14 sm:flex-row sm:items-center sm:gap-6">
          {icon && <div className={`-me-3 hidden sm:block ${description ? "self-start" : ""}`}>{icon}</div>}
          <div className="min-w-0 flex-1">
            {name}
            {about}
          </div>
          {children !== undefined && <div className="flex-shrink-0 sm:max-w-[60%]">{children}</div>}
        </div>
      ) : (
        <div data-setting={label} className="flex min-h-14 flex-col justify-center px-[var(--row-inset,1rem)] py-3">
          <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
            {icon}
            {name}
            {children !== undefined && <div className="min-w-0 max-w-full">{children}</div>}
          </div>
          {about}
        </div>
      )}
    </RowLabelId.Provider>
  );
}

/** Content that needs the card's whole width, like a list or an editor. */
export function Block({ children }: { children: React.ReactNode }) {
  return <div className="px-[var(--row-inset,1rem)] py-4">{children}</div>;
}

/** Drawn 20 px high; the `before` layer takes clicks around it, so the target is 24. */
export function Toggle({
  checked,
  onChange,
  label,
  disabled,
}: {
  checked: boolean;
  onChange: (value: boolean) => void;
  label?: string;
  disabled?: boolean;
}) {
  const labelId = useContext(RowLabelId);
  return (
    <button
      type="button"
      id={labelId}
      onClick={() => onChange(!checked)}
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      className={`relative block h-5 w-9 flex-shrink-0 before:absolute before:-inset-0.5 rounded-pill outline-none transition-colors duration-150 focus-visible:ring-2 focus-visible:ring-focus focus-visible:ring-offset-2 focus-visible:ring-offset-surface-canvas disabled:cursor-not-allowed disabled:opacity-40 ${
        checked ? "bg-accent-ink" : "bg-rule-control"
      }`}
    >
      <span
        className={`absolute start-0.5 top-0.5 block h-4 w-4 rounded-full bg-surface-base shadow-[0_1px_2px_rgba(0,0,0,0.2)] transition-transform duration-150 ${
          checked ? "translate-x-4 rtl:-translate-x-4" : ""
        }`}
      />
    </button>
  );
}

/** A tick box for one item of a list, such as a model offered in the picker. */
export function Check({ checked, onChange, label }: { checked: boolean; onChange: (value: boolean) => void; label: string }) {
  return (
    <span className="relative inline-flex h-[18px] w-[18px] flex-shrink-0">
      <input
        type="checkbox"
        checked={checked}
        onChange={(event) => onChange(event.target.checked)}
        aria-label={label}
        className="peer absolute inset-0 m-0 h-full w-full cursor-pointer appearance-none rounded-[6px] shadow-[inset_0_0_0_1.5px_var(--rule-control)] outline-none transition-colors duration-150 checked:bg-action-bg checked:shadow-none hover:shadow-[inset_0_0_0_1.5px_var(--text-secondary)] checked:hover:shadow-none focus-visible:ring-2 focus-visible:ring-focus focus-visible:ring-offset-2 focus-visible:ring-offset-surface-canvas motion-reduce:transition-none"
      />
      <svg
        aria-hidden
        viewBox="0 0 12 12"
        fill="none"
        className="pointer-events-none absolute inset-0 m-auto h-3 w-3 scale-50 text-action-fg opacity-0 transition duration-150 ease-out peer-checked:scale-100 peer-checked:opacity-100 motion-reduce:transition-none"
      >
        <path d="M2.5 6.3 5 8.6 9.5 3.6" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </span>
  );
}

/** A choice of a few, shown all at once. */
export function Segmented<T extends string>({
  value,
  options,
  onChange,
  label,
}: {
  value: T;
  options: { id: T; label: string }[];
  onChange: (value: T) => void;
  label: string;
}) {
  return (
    <SegmentedControl
      ariaLabel={label}
      value={value}
      options={options.map((option) => ({ value: option.id, label: option.label }))}
      onChange={onChange}
    />
  );
}

export interface SelectOption {
  id: string;
  label: string;
  hint?: string;
  /** Drawn before the label, in the menu and on the button. */
  leading?: React.ReactNode;
  /** The option is this model: its logo leads the label, or the one of `groupType`. */
  model?: string;
  /** A heading shown above the first option of each run with the same group. */
  group?: string;
  /** The provider type whose logo leads the group heading; "draggy" is the local engine. */
  groupType?: string;
  /** Shown but not choosable, with its hint saying why. */
  disabled?: boolean;
}

/** A provider can list hundreds of models, so an option scrolled out of view is not laid out.
 * The height is an option's own, less its padding. */
const SKIP_UNSEEN = "[content-visibility:auto] [contain-intrinsic-block-size:auto_1.21875rem]";

/** The gap between a select's button and its list, and the one the list keeps to the window's edge. */
const LIST_MARGIN = 14;

/** A choice of many, in a menu. A value missing from the options is still shown, or a removed
 * model would be swapped silently the moment this renders. */
export function Select({
  value,
  options,
  onChange,
  label,
  placeholder = "–",
  className = "w-full sm:w-60",
}: {
  value: string;
  options: SelectOption[];
  onChange: (value: string) => void;
  label: string;
  placeholder?: string;
  /** The width; settings rows keep the default. */
  className?: string;
}) {
  const [open, setOpen] = useState(false);
  /** The option the arrow keys are on, by id, since the list can change while it is open. */
  const [activeId, setActiveId] = useState("");
  const boxRef = useRef<HTMLDivElement>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const activeRef = useRef<HTMLButtonElement>(null);
  const listId = useId();
  useDismiss(open, [boxRef], (reason) => {
    setOpen(false);
    if (reason === "escape") buttonRef.current?.focus();
  });
  const listRef = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<{ above: boolean; maxHeight: number } | null>(null);

  // Under the button, or above it where the window ends too soon, and never past the window's edge.
  useLayoutEffect(() => {
    const box = boxRef.current?.getBoundingClientRect();
    if (!open || !box || !listRef.current) return;
    const under = window.innerHeight - box.bottom - LIST_MARGIN;
    const over = box.top - LIST_MARGIN;
    const height = listRef.current.offsetHeight;
    const above = height > under && over > under;
    setPlace({ above, maxHeight: Math.min(height, above ? over : under) });
    return () => setPlace(null);
  }, [open]);

  useLayoutEffect(() => {
    const list = listRef.current;
    const active = activeRef.current;
    if (place && list && active) list.scrollTop = active.offsetTop - (list.clientHeight - active.offsetHeight) / 2;
  }, [place]);

  const listed =
    value && !options.some((option) => option.id === value)
      ? [{ id: value, label: value }, ...options]
      : options;
  const selected = listed.find((option) => option.id === value);
  const listsModels = listed.some((option) => option.model);
  const leadingOf = (option: SelectOption) =>
    option.model ? <ModelIcon model={option.model} type={option.groupType} name={option.group ?? option.label} /> : option.leading;
  const choosable = listed.filter((option) => !option.disabled);
  const active = choosable.find((option) => option.id === activeId) ?? choosable[0];
  const optionId = (option: SelectOption) => `${listId}-${listed.indexOf(option)}`;

  // The focus stays on the button while the list is open. A click alone would not put it there on macOS.
  const show = () => {
    setActiveId(value);
    setOpen(true);
    buttonRef.current?.focus();
  };
  const choose = (option: SelectOption) => {
    onChange(option.id);
    setOpen(false);
    buttonRef.current?.focus();
  };

  const onKeyDown = (event: React.KeyboardEvent) => {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    if (!open) {
      if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
      event.preventDefault();
      show();
      return;
    }
    if (isTab(event)) {
      setOpen(false);
      return;
    }
    const at = choosable.indexOf(active);
    const last = choosable.length - 1;
    const moves: Partial<Record<string, number>> = { ArrowDown: Math.min(at + 1, last), ArrowUp: Math.max(at - 1, 0), Home: 0, End: last };
    const next = moves[event.key];
    const picks = event.key === "Enter" || event.key === " ";
    if (next === undefined && !picks) return;
    event.preventDefault();
    if (next !== undefined && active) {
      setActiveId(choosable[next].id);
      document.getElementById(optionId(choosable[next]))?.scrollIntoView?.({ block: "nearest" });
    }
    // The key that opened the list, still held down, must not choose from it.
    else if (picks && active && !event.repeat) choose(active);
  };

  return (
    <div className={`relative ${className}`} ref={boxRef}>
      <button
        ref={buttonRef}
        type="button"
        // On a plain button the label replaces the text inside; a combobox has the text as its value beside the label.
        role="combobox"
        onClick={() => (open ? setOpen(false) : show())}
        onKeyDown={onKeyDown}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? listId : undefined}
        aria-activedescendant={open && active ? optionId(active) : undefined}
        aria-label={label}
        className="flex h-8 w-full items-center gap-2 rounded-sm bg-surface-base px-3 text-start text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] outline-none hover:bg-surface-raised focus-visible:ring-2 focus-visible:ring-focus"
      >
        {selected && leadingOf(selected)}
        <span className="min-w-0 flex-1 truncate">{selected?.label || value || placeholder}</span>
        <Icon
          name="caret-down"
          size={14}
          className={`flex-shrink-0 text-text-tertiary transition-transform ${open ? "rotate-180" : ""}`}
        />
      </button>

      {open && (
        <div
          ref={listRef}
          id={listId}
          role="listbox"
          aria-label={label}
          // A press in the list would take the focus from the button, and the arrow keys with it.
          onMouseDown={(event) => event.preventDefault()}
          className={`${FLOAT_CLASSES} start-0 end-0 ${place?.above ? "bottom-full mb-1.5" : "top-full mt-1.5"} max-h-64 overflow-y-auto py-1`}
          style={{ maxHeight: place?.maxHeight }}
        >
          {listed.length === 0 ? (
            <p className="px-3 py-1.5 text-text-tertiary">{placeholder}</p>
          ) : (
            listed.map((option, index) => [
              option.group && option.group !== listed[index - 1]?.group && (
                <p key={`group-${option.group}`} className="flex items-center gap-1.5 px-3 pb-1 pt-2 text-[0.75rem] font-medium text-text-secondary">
                  {option.groupType === "draggy" ? (
                    <Logo className="w-3 h-3 flex-shrink-0 text-text-primary" />
                  ) : (
                    option.groupType && <ProviderIcon type={option.groupType} name={option.group} size="w-3 h-3" />
                  )}
                  <span className="truncate">{option.group}</span>
                </p>
              ),
              <button
                key={option.id || "automatic"}
                ref={option === active ? activeRef : undefined}
                id={optionId(option)}
                type="button"
                role="option"
                tabIndex={-1}
                aria-selected={option.id === value}
                aria-disabled={option.disabled || undefined}
                disabled={option.disabled}
                onClick={() => choose(option)}
                onMouseMove={() => setActiveId(option.id)}
                className={`${listsModels ? SKIP_UNSEEN : ""} flex w-full items-center gap-2 px-3 py-1.5 text-start outline-none disabled:text-text-tertiary ${option === active ? "bg-surface-raised" : ""}`}
              >
                {leadingOf(option) ?? (listsModels && <span className="w-4 flex-shrink-0" />)}
                <span className="min-w-0 flex-1 truncate">{option.label}</span>
                {option.hint && <span className="flex-shrink-0 text-[0.75rem] text-text-tertiary">{option.hint}</span>}
                <span className="w-4 flex-shrink-0">{option.id === value && <Icon name="check" size={16} />}</span>
              </button>,
            ])
          )}
        </div>
      )}
    </div>
  );
}

export function Button({
  onClick,
  children,
  tone = "plain",
  disabled,
  expanded,
}: {
  onClick: () => void;
  children: React.ReactNode;
  tone?: "plain" | "primary" | "danger";
  disabled?: boolean;
  /** For a button that shows or hides a panel. */
  expanded?: boolean;
}) {
  const variant = tone === "plain" ? "secondary" : tone;
  return (
    <UiButton variant={variant} size="dense" onClick={onClick} disabled={disabled} aria-expanded={expanded} className="whitespace-nowrap">
      {children}
    </UiButton>
  );
}

/** A labelled field for panels that still stack their parts, like statistics. */
export function Field({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="space-y-3">
      <p className="text-[0.8125rem] font-medium leading-5 text-text-secondary">{label}</p>
      {children}
    </div>
  );
}

/** A small label beside a name: what a model can do, or where it is used. */
export function Badge({
  children,
  strong,
  title,
}: {
  children: React.ReactNode;
  strong?: boolean;
  title?: string;
}) {
  return (
    <span
      title={title}
      className={`flex-shrink-0 rounded-pill px-2 py-0.5 text-[0.6875rem] font-medium leading-4 ${
        strong ? "bg-action-bg text-action-fg" : "bg-surface-raised text-text-secondary"
      }`}
    >
      {children}
    </span>
  );
}

export function Stat({ label, value }: { label: string; value: string }) {
  return (
    <div className="min-w-0">
      <p className="text-[0.75rem] leading-4 text-text-secondary">{label}</p>
      <p className="mt-0.5 text-[1.125rem] font-semibold leading-6 tabular-nums text-text-primary">{value}</p>
    </div>
  );
}

/** Asks before something that cannot be undone. */
export function ConfirmDialog({
  title,
  body,
  confirmLabel,
  cancelLabel,
  onConfirm,
  onCancel,
  tone = "danger",
  children,
}: {
  title: string;
  body: string;
  confirmLabel: string;
  cancelLabel: string;
  onConfirm: () => void;
  onCancel: () => void;
  /** Red for what cannot be undone; the primary look for a choice that only goes ahead. */
  tone?: "danger" | "primary";
  children?: React.ReactNode;
}) {
  return (
    <Dialog
      open
      onClose={onCancel}
      title={title}
      description={body}
      closeLabel={cancelLabel}
      actions={
        <>
          <UiButton variant="secondary" onClick={onCancel}>
            {cancelLabel}
          </UiButton>
          <UiButton variant={tone} onClick={onConfirm}>
            {confirmLabel}
          </UiButton>
        </>
      }
    >
      {children}
    </Dialog>
  );
}
