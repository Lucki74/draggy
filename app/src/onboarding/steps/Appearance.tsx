import { Group, Row, Select } from "../../settings/Controls";
import { TEXT_SIZE_OPTIONS, textSizePx } from "../../app/settings";
import { languages } from "../../translations";
import ThemeCards from "../../settings/ThemeCards";
import { LanguageFlag } from "../../ui/LanguageFlag";
import type { AppSettings, Language } from "../../types";
import { AccentPicker } from "../../settings/AccentPicker";
import StepHeader from "./StepHeader";

type Theme = AppSettings["theme"];

export default function Appearance({
  theme,
  accent,
  textSize,
  language,
  onTheme,
  onAccent,
  onTextSize,
  onLanguage,
  t,
}: {
  theme: Theme;
  accent: string;
  textSize: number;
  language: Language;
  onTheme: (theme: Theme) => void;
  onAccent: (accent: string) => void;
  onTextSize: (textSize: number) => void;
  onLanguage: (language: Language) => void;
  t: (key: string) => string;
}) {
  return (
    <div className="space-y-8">
      <StepHeader title={t("onbAppearanceTitle")} />

      <ThemeCards value={theme} onChange={onTheme} t={t} />

      <Group boxed>
        <Row label={t("accentColor")}>
          <AccentPicker value={accent} onChange={onAccent} t={t} />
        </Row>
        <Row label={t("language")}>
          <Select
            label={t("language")}
            value={language}
            options={languages.map((entry) => ({ id: entry.code, label: entry.name, leading: <LanguageFlag language={entry.code} /> }))}
            onChange={(value) => onLanguage(value as Language)}
          />
        </Row>
        <Row label={t("textSize")}>
          <Select
            label={t("textSize")}
            value={String(textSizePx(textSize))}
            options={TEXT_SIZE_OPTIONS}
            onChange={(size) => onTextSize(Number(size))}
          />
        </Row>
      </Group>
    </div>
  );
}
