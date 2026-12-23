import { Button } from "../ui/Button";
import { Icon } from "../ui/icons/Icon";
import { Fuse } from "../ui/signature/Fuse";
import { formatBytes } from "../formatBytes";
import { voicePackProgress } from "./useVoicePack";
import type { VoicePack } from "./useVoicePack";

/** What Talk shows before its first conversation: what the voice pack is, what it weighs, and a
 * button. Nothing is fetched until that button is pressed. */

const PARTS = ["voicePackHears", "voicePackWrites", "voicePackSpeaks"] as const;

/** Shown when Rust has not summed the files yet. */
const APPROXIMATE_BYTES = 590e6;

interface VoicePackSetupProps {
  pack: VoicePack;
  language: string;
  t: (key: string) => string;
  onBack: () => void;
}

export default function VoicePackSetup({ pack, language, t, onBack }: VoicePackSetupProps) {
  const size = formatBytes(pack.status?.totalBytes || APPROXIMATE_BYTES, language);
  const line = voicePackProgress(pack, t);

  return (
    <section
      aria-labelledby="voice-pack-title"
      className="float-in w-full max-w-md rounded-md bg-surface-base p-6 shadow-[0_0_0_1px_var(--rule-strong)]"
    >
      <h2 id="voice-pack-title" className="text-[1.125rem] font-semibold leading-7 text-text-primary">
        {t("voicePackTitle")}
      </h2>
      <p className="mt-1 text-[0.875rem] leading-6 text-text-secondary">{t("voicePackBody")}</p>

      <ul className="mt-4 space-y-2">
        {PARTS.map((key) => (
          <li key={key} className="flex items-start gap-2 text-[0.8125rem] leading-5 text-text-primary">
            <Icon name="check" size={16} className="mt-0.5 flex-shrink-0 text-text-tertiary" aria-hidden />
            <span>{t(key)}</span>
          </li>
        ))}
      </ul>

      <p className="mt-4 text-[0.75rem] leading-5 text-text-tertiary">{t("voicePackSize").replace("{size}", size)}</p>

      {pack.downloading ? (
        <div className="mt-5 space-y-3">
          <Fuse progress={pack.progress ? pack.progress.percent / 100 : undefined} label={line} />
          <div className="flex items-center justify-between gap-3">
            <p role="status" className="min-w-0 truncate text-[0.8125rem] tabular-nums text-text-secondary">
              {line}
            </p>
            <Button variant="secondary" onClick={pack.cancel}>
              {t("cancel")}
            </Button>
          </div>
        </div>
      ) : (
        <>
          {pack.error !== null && (
            <p role="alert" className="mt-4 flex items-start gap-2 text-[0.8125rem] leading-5 text-danger">
              <Icon name="warning-circle" size={16} className="mt-0.5 flex-shrink-0" aria-hidden />
              <span className="min-w-0 break-words">{pack.error || t("downloadFailed")}</span>
            </p>
          )}
          <div className="mt-5 flex flex-wrap items-center gap-2">
            <Button icon={<Icon name="download-simple" size={16} aria-hidden />} onClick={pack.download}>
              {t("voicePackDownload")}
            </Button>
            <Button variant="ghost" onClick={onBack}>
              {t("voicePackBack")}
            </Button>
          </div>
        </>
      )}
    </section>
  );
}
