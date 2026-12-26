import { useRef, useState } from "react";
import { Button } from "../ui/Button";
import { Icon } from "../ui/icons/Icon";
import { IconButton } from "../ui/IconButton";
import { Block, Group } from "./Controls";
import { applyAccent } from "../app/accent";
import { applyTheme, colorTheme } from "../app/themes";
import {
  applyThemePack,
  exportCurrentThemePack,
  parseThemePack,
  readActiveThemePackId,
  readThemePacks,
  removeThemePack,
  saveThemePack,
  setActiveThemePackId,
  themePackWarnings,
  type ThemePack,
} from "../app/themePacks";
import type { AppSettings } from "../types";

interface ThemePacksSectionProps {
  settings: AppSettings;
  t: (key: string) => string;
}

/** Import, preview, apply, export and delete shareable Draggy theme packs. */
export function ThemePacksSection({ settings, t }: ThemePacksSectionProps) {
  const [packs, setPacks] = useState<ThemePack[]>(() => readThemePacks());
  const [activeId, setActiveId] = useState<string | null>(() => readActiveThemePackId());
  const [pasted, setPasted] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [warnings, setWarnings] = useState<string[]>([]);
  const fileRef = useRef<HTMLInputElement>(null);

  const importRaw = (raw: string) => {
    const result = parseThemePack(raw);
    if (!result.ok) {
      setError(result.error);
      setWarnings([]);
      return;
    }
    setError(null);
    setWarnings(
      result.warnings.map((w) =>
        t("themePackLowContrast").replace("{ratio}", String(w.ratio)),
      ),
    );
    setPacks(saveThemePack(result.pack));
    setPasted("");
  };

  const onFile = async (event: React.ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    importRaw(await file.text());
  };

  const exportPack = () => {
    const json = exportCurrentThemePack(settings);
    const blob = new Blob([json], { type: "application/json" });
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement("a");
    anchor.href = url;
    anchor.download = "draggy-theme-pack.json";
    anchor.click();
    URL.revokeObjectURL(url);
  };

  const applyPack = (pack: ThemePack) => {
    applyThemePack(pack);
    setActiveThemePackId(pack.id);
    setActiveId(pack.id);
  };

  const deletePack = (id: string) => {
    setPacks(removeThemePack(id));
    if (activeId === id) {
      setActiveId(null);
      const prefersDark = window.matchMedia?.("(prefers-color-scheme: dark)").matches ?? true;
      const dark = applyTheme(settings.theme, prefersDark);
      applyAccent(settings.accent, dark, colorTheme(settings.theme)?.raised);
    }
  };

  return (
    <Group title={t("themePacksTitle")}>
      <Block>
        <div className="space-y-3">
          <div className="flex flex-wrap items-center gap-2">
            <input
              ref={fileRef}
              type="file"
              accept=".json,application/json"
              className="hidden"
              onChange={(event) => void onFile(event)}
            />
            <Button
              variant="secondary"
              size="dense"
              icon={<Icon name="plus" size={14} />}
              onClick={() => fileRef.current?.click()}
            >
              {t("themePackImportFile")}
            </Button>
            <Button
              variant="secondary"
              size="dense"
              icon={<Icon name="download-simple" size={14} />}
              onClick={exportPack}
            >
              {t("themePackExport")}
            </Button>
          </div>

          <div className="space-y-1.5">
            <textarea
              value={pasted}
              onChange={(event) => setPasted(event.target.value)}
              placeholder={t("themePackPastePlaceholder")}
              aria-label={t("themePackPastePlaceholder")}
              rows={3}
              className="w-full rounded-sm bg-surface-base px-2.5 py-2 font-mono text-[0.75rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] outline-none placeholder:text-text-tertiary focus-visible:ring-2 focus-visible:ring-focus"
            />
            <div className="flex items-center gap-2">
              <Button
                variant="secondary"
                size="dense"
                disabled={!pasted.trim()}
                icon={<Icon name="palette" size={14} />}
                onClick={() => importRaw(pasted)}
              >
                {t("themePackImportPaste")}
              </Button>
            </div>
          </div>

          {error && (
            <p role="alert" className="text-[0.75rem] text-danger">
              {error}
            </p>
          )}
          {warnings.length > 0 && (
            <ul className="space-y-1">
              {warnings.map((warning, index) => (
                <li key={index} className="flex items-center gap-1.5 text-[0.75rem] text-warning">
                  <Icon name="warning" size={13} className="flex-shrink-0" />
                  <span>{warning}</span>
                </li>
              ))}
            </ul>
          )}

          {packs.length === 0 ? (
            <p className="text-[0.75rem] text-text-tertiary">{t("themePackEmpty")}</p>
          ) : (
            <ul className="divide-y divide-rule rounded-sm bg-surface-base shadow-[inset_0_0_0_1px_var(--rule-control)]">
              {packs.map((pack) => {
                const packWarnings = themePackWarnings(pack);
                const applied = activeId === pack.id;
                return (
                  <li key={pack.id} className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-[0.75rem]">
                    <div className="flex min-w-0 items-center gap-2.5">
                      <span
                        aria-hidden="true"
                        className="flex h-6 w-10 flex-shrink-0 items-center justify-center rounded-xs text-[0.6875rem] font-medium shadow-[0_0_0_1px_var(--rule-strong)]"
                        style={{ backgroundColor: pack.colors.canvas, color: pack.colors.text }}
                      >
                        Aa
                      </span>
                      <div className="min-w-0">
                        <p className="truncate font-medium text-text-primary">{pack.name}</p>
                        {packWarnings.length > 0 && (
                          <p className="flex items-center gap-1 text-[0.6875rem] text-warning">
                            <Icon name="warning" size={12} className="flex-shrink-0" />
                            <span>{t("themePackLowContrast").replace("{ratio}", String(packWarnings[0].ratio))}</span>
                          </p>
                        )}
                      </div>
                    </div>
                    <div className="flex items-center gap-1.5">
                      <Button
                        variant={applied ? "primary" : "secondary"}
                        size="dense"
                        icon={applied ? <Icon name="check" size={13} /> : undefined}
                        onClick={() => applyPack(pack)}
                      >
                        {applied ? t("themePackApplied") : t("themePackApply")}
                      </Button>
                      <IconButton
                        name="trash"
                        label={`${t("delete")}: ${pack.name}`}
                        size="dense"
                        onClick={() => deletePack(pack.id)}
                      />
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      </Block>
    </Group>
  );
}
