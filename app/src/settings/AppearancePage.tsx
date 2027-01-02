import { AccentPicker } from "./AccentPicker";
import { Block, Group, Page, Row, Select, Toggle } from "./Controls";
import { ThemePacksSection } from "./ThemePacksSection";
import { THEME_PALETTES } from "../onboarding/palettes";
import { COLOR_THEMES, withSystem, withTheme } from "../app/themes";
import { clearActiveThemePack, paintAppearance } from "../app/themePacks";
import { TEXT_SIZE_OPTIONS, textSizePx } from "../app/settings";
import type { AppSettings, FixedTheme, ThemeChoice } from "../types";

type Translate = (key: string) => string;

interface Tile {
  id: FixedTheme;
  label: string;
  canvas: string;
  text: string;
}

const tile = ({ id, label, canvas, text }: Tile): Tile => ({ id, label, canvas, text });

const DARK_TILES: Tile[] = [
  { id: "dark", label: "dark", canvas: THEME_PALETTES.dark.canvas, text: THEME_PALETTES.dark.primary },
  ...COLOR_THEMES.filter((theme) => theme.dark).map(tile),
];

const LIGHT_TILES: Tile[] = [
  { id: "light", label: "light", canvas: THEME_PALETTES.light.canvas, text: THEME_PALETTES.light.primary },
  ...COLOR_THEMES.filter((theme) => !theme.dark).map(tile),
];

/** The chat screen drawn in plain shapes, in the colours the app is showing now. */
function Showcase() {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 640 240"
      className="block h-auto w-full max-w-[40rem] rounded-md bg-surface-canvas shadow-[0_0_0_1px_var(--rule-strong)] rtl:-scale-x-100"
    >
      <rect x="159" width="1" height="240" fill="var(--rule-strong)" />
      <rect x="16" y="20" width="56" height="8" rx="4" fill="var(--rule-control)" />
      <rect x="12" y="42" width="136" height="28" rx="8" fill="var(--surface-raised)" />
      <rect x="24" y="52" width="92" height="8" rx="4" fill="var(--text-secondary)" />
      <rect x="24" y="84" width="104" height="8" rx="4" fill="var(--rule-control)" />
      <rect x="24" y="112" width="76" height="8" rx="4" fill="var(--rule-control)" />
      <rect x="24" y="140" width="96" height="8" rx="4" fill="var(--rule-control)" />

      <rect x="408" y="20" width="212" height="36" rx="18" fill="var(--surface-raised)" />
      <rect x="426" y="34" width="176" height="8" rx="4" fill="var(--text-secondary)" />
      <rect x="180" y="80" width="300" height="8" rx="4" fill="var(--text-tertiary)" />
      <rect x="180" y="100" width="150" height="8" rx="4" fill="var(--text-tertiary)" />
      <rect x="338" y="100" width="64" height="8" rx="4" fill="var(--accent)" />
      <rect x="180" y="120" width="220" height="8" rx="4" fill="var(--text-tertiary)" />

      <rect x="180.5" y="179.5" width="439" height="40" rx="20" fill="var(--surface-base)" stroke="var(--rule-control)" />
      <rect x="200" y="196" width="96" height="8" rx="4" fill="var(--rule-control)" />
      <circle cx="600" cy="199.5" r="13" fill="var(--accent)" />
    </svg>
  );
}

function ThemeTiles({ label, tiles, value, onChange, t }: { label: string; tiles: Tile[]; value: FixedTheme; onChange: (theme: FixedTheme) => void; t: Translate }) {
  return (
    <div role="radiogroup" aria-label={label} className="flex flex-wrap gap-4">
      {tiles.map((one) => {
        const selected = one.id === value;
        return (
          <button
            key={one.id}
            type="button"
            role="radio"
            aria-checked={selected}
            onClick={() => onChange(one.id)}
            className="group w-20 rounded-md outline-none focus-visible:ring-2 focus-visible:ring-focus focus-visible:ring-offset-2 focus-visible:ring-offset-surface-canvas"
          >
            <span
              aria-hidden="true"
              className={`flex h-12 items-center justify-center rounded-md text-[0.9375rem] font-medium transition-shadow ${
                selected
                  ? "shadow-[0_0_0_2px_var(--text-primary)]"
                  : "shadow-[0_0_0_1px_var(--rule-strong)] group-hover:shadow-[0_0_0_1px_var(--rule-control)]"
              }`}
              style={{ backgroundColor: one.canvas, color: one.text }}
            >
              Aa
            </span>
            <span className={`mt-1.5 block text-[0.75rem] leading-4 ${selected ? "font-medium text-text-primary" : "text-text-secondary"}`}>
              {t(one.label)}
            </span>
          </button>
        );
      })}
    </div>
  );
}

/** How the app looks: a drawing of the result, then what changes it. */
export default function AppearancePage({
  settings,
  onUpdate,
  t,
}: {
  settings: AppSettings;
  onUpdate: (patch: Partial<AppSettings>) => void;
  t: Translate;
}) {
  // Choosing a theme or an accent turns a theme pack off, or the choice would not show.
  const choose = (patch: Partial<ThemeChoice & Pick<AppSettings, "accent">>) => {
    clearActiveThemePack();
    onUpdate(patch);
    paintAppearance({ ...settings, ...patch }, patch.accent ?? settings.accent);
  };
  const setTheme = (theme: FixedTheme) => choose(withTheme(settings, theme));
  const matchSystem = (on: boolean) => choose(withSystem(settings, on, window.matchMedia?.("(prefers-color-scheme: dark)").matches ?? true));
  const { theme, lightTheme = "light", darkTheme = "dark" } = settings;
  const matches = theme === "system";

  return (
    <Page title={t("appearance")}>
      <Showcase />

      <Group>
        <Row label={t("themeSystem")} description={t("themeSystemHint")}>
          <Toggle label={t("themeSystem")} checked={matches} onChange={matchSystem} />
        </Row>
        <Row label={t("accentColor")}>
          <AccentPicker value={settings.accent} onChange={(accent) => choose({ accent })} t={t} />
        </Row>
        <Row label={t("textSize")}>
          <Select
            className="w-24"
            label={t("textSize")}
            value={String(textSizePx(settings.textSize))}
            options={TEXT_SIZE_OPTIONS}
            onChange={(size) => onUpdate({ textSize: Number(size) })}
          />
        </Row>
      </Group>

      <div data-setting={t("theme")} className="space-y-8">
        <Group title={t("darkThemes")}>
          <Block>
            <ThemeTiles label={t("darkThemes")} tiles={DARK_TILES} value={matches ? darkTheme : theme} onChange={setTheme} t={t} />
          </Block>
        </Group>
        <Group title={t("lightThemes")}>
          <Block>
            <ThemeTiles label={t("lightThemes")} tiles={LIGHT_TILES} value={matches ? lightTheme : theme} onChange={setTheme} t={t} />
          </Block>
        </Group>
      </div>

      <ThemePacksSection settings={settings} t={t} />
    </Page>
  );
}
