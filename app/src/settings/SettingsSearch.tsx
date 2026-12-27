import { useEffect, useId, useMemo, useRef, useState } from "react";
import { fill } from "../onboarding/text";
import { FLOAT_CLASSES, useDismiss } from "../ui/float";
import { Icon } from "../ui/icons/Icon";
import { composing, modHeld } from "../ui/shortcuts";
import { markMatches, searchSettings, type SettingResult } from "./search";

/** Settings most people look for, offered when a search finds nothing. */
const EXAMPLES = ["theme", "apiServerKey", "sandboxTitle"];

function Marked({ text, query }: { text: string; query: string }) {
  return markMatches(text, query).map((part, index) =>
    part.hit ? (
      <mark key={index} className="bg-transparent font-semibold text-accent-ink">
        {part.text}
      </mark>
    ) : (
      <span key={index}>{part.text}</span>
    ),
  );
}

/** The search box above the pages, with the settings it finds in a list under it. */
export default function SettingsSearch({
  language,
  active,
  onChoose,
  t,
}: {
  language: string;
  /** Whether settings are on screen, since the page stays mounted while they are not. */
  active: boolean;
  onChoose: (result: SettingResult) => void;
  t: (key: string) => string;
}) {
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState(false);
  const [current, setCurrent] = useState(0);
  const boxRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const id = useId();

  // Opening settings again starts a new search.
  const [wasActive, setWasActive] = useState(active);
  if (active !== wasActive) {
    setWasActive(active);
    setQuery("");
    setOpen(false);
  }

  const results = useMemo(() => searchSettings(query, language), [query, language]);
  const showing = open && query.trim() !== "";

  const search = (next: string) => {
    setQuery(next);
    setCurrent(0);
    setOpen(true);
  };
  const choose = (result: SettingResult | undefined) => {
    if (!result) return;
    setOpen(false);
    onChoose(result);
  };

  useDismiss(showing, [boxRef], (reason) => {
    setOpen(false);
    if (reason === "escape") setQuery("");
  });

  useEffect(() => {
    if (!active) return;
    const onKey = (event: KeyboardEvent) => {
      if (!modHeld(event) || event.shiftKey || event.altKey) return;
      // A Russian keyboard types "а" with that key, so there its place counts.
      if (/^[a-z]$/i.test(event.key) ? event.key.toLowerCase() !== "f" : event.code !== "KeyF") return;
      event.preventDefault();
      inputRef.current?.focus();
      inputRef.current?.select();
      setOpen(true);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active]);

  useEffect(() => {
    listRef.current?.children[current]?.scrollIntoView?.({ block: "nearest" });
  }, [current, results]);

  const onKeyDown = (event: React.KeyboardEvent) => {
    if (composing(event)) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (!showing) return setOpen(true);
      const step = event.key === "ArrowDown" ? 1 : -1;
      if (results.length) setCurrent((current + step + results.length) % results.length);
    } else if (event.key === "Enter") {
      event.preventDefault();
      if (showing) choose(results[current]);
      else setOpen(true);
    } else if (event.key === "Escape" && query) {
      event.stopPropagation();
      setQuery("");
    }
  };

  return (
    <div
      ref={boxRef}
      className="relative"
      onBlur={(event) => {
        if (!boxRef.current?.contains(event.relatedTarget)) setOpen(false);
      }}
    >
      <label className="flex h-8 items-center gap-2 rounded-sm bg-surface-base px-2.5 shadow-[inset_0_0_0_1px_var(--rule-control)] focus-within:ring-2 focus-within:ring-focus">
        <Icon name="magnifying-glass" size={14} className="flex-shrink-0 text-text-tertiary" />
        <input
          ref={inputRef}
          type="search"
          role="combobox"
          value={query}
          onChange={(event) => search(event.target.value)}
          onFocus={() => setOpen(true)}
          onKeyDown={onKeyDown}
          placeholder={t("settingsSearch")}
          aria-label={t("settingsSearch")}
          aria-autocomplete="list"
          aria-expanded={showing && results.length > 0}
          aria-controls={showing && results.length > 0 ? `${id}-list` : undefined}
          aria-activedescendant={showing && results[current] ? `${id}-${current}` : undefined}
          autoComplete="off"
          spellCheck={false}
          className="min-w-0 flex-1 self-stretch bg-transparent text-[0.8125rem] text-text-primary outline-none placeholder:text-text-tertiary [&::-webkit-search-cancel-button]:hidden"
        />
      </label>

      <p role="status" className="sr-only">
        {showing && results.length > 0 && fill(t("settingsResultCount"), { count: String(results.length) })}
      </p>

      {showing && (
        <div className={`${FLOAT_CLASSES} start-0 top-full mt-1.5 max-h-[min(30rem,70vh)] w-[min(26rem,calc(100vw-2rem))] overflow-y-auto py-1`}>
          {results.length > 0 ? (
            <ul ref={listRef} id={`${id}-list`} role="listbox" aria-label={t("settingsSearch")}>
              {results.map((result, index) => (
                <li
                  key={result.id}
                  id={`${id}-${index}`}
                  role="option"
                  aria-selected={index === current}
                  onMouseDown={(event) => event.preventDefault()}
                  onMouseMove={() => setCurrent(index)}
                  onClick={() => choose(result)}
                  className={`flex cursor-pointer items-start gap-3 px-3 py-2 ${index === current ? "bg-surface-raised" : ""}`}
                >
                  <Icon name={result.icon} size={16} className="mt-0.5 flex-shrink-0 text-text-tertiary" />
                  <span className="min-w-0 flex-1">
                    <span className="block text-[0.8125rem] leading-5 text-text-primary">
                      <Marked text={result.name} query={query} />
                    </span>
                    <span className="block truncate text-[0.75rem] leading-4 text-text-secondary">{result.place.join(" › ")}</span>
                    {result.note && (
                      <span className="mt-0.5 line-clamp-2 text-[0.75rem] leading-4 text-text-tertiary">
                        <Marked text={result.note} query={query} />
                      </span>
                    )}
                  </span>
                </li>
              ))}
            </ul>
          ) : (
            <div className="px-3 py-2">
              <p role="status" className="text-[0.8125rem] leading-5 text-text-primary">
                {fill(t("settingsNoMatch"), { query: query.trim() })}
              </p>
              <p className="mt-1 text-[0.75rem] leading-4 text-text-secondary">{t("settingsNoMatchHint")}</p>
              <div className="mt-2 flex flex-wrap gap-1.5">
                {EXAMPLES.map((key) => (
                  <button
                    key={key}
                    type="button"
                    onClick={() => {
                      search(t(key));
                      inputRef.current?.focus();
                    }}
                    className="rounded-pill bg-surface-raised px-2.5 py-1 text-[0.75rem] leading-4 text-text-primary outline-none hover:text-accent-ink focus-visible:ring-2 focus-visible:ring-focus"
                  >
                    {t(key)}
                  </button>
                ))}
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
