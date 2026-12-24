import type { ModelLocationCandidate, ModelLocationState } from "../../types";
import { formatBytes } from "../../formatBytes";
import { fill } from "../text";
import { Button } from "../../ui/Button";
import { Choice } from "./Choice";

export interface StoreModelsProps {
  state: ModelLocationState;
  /** A download is under way or done, so the folder can no longer change. */
  busy: boolean;
  error: string | null;
  onSelect: (path: string) => void;
  onBrowse: () => void;
  language: string;
  t: (key: string) => string;
}

/** Where models are saved: one card per drive, and a folder of the user's own. */
export default function StoreModels({ state, busy, error, onSelect, onBrowse, language, t }: StoreModelsProps) {
  const speed = (drive: ModelLocationCandidate) =>
    ({ nvme: "NVMe SSD", ssd: "SSD", hdd: t("onbStoreHdd"), unknown: "" })[drive.speed];
  const details = (drive: ModelLocationCandidate) =>
    [
      speed(drive),
      drive.system ? t("onbStoreSystem") : "",
      drive.external ? t("onbStoreExternal") : "",
      fill(t("onbStoreFree"), { size: formatBytes(drive.freeBytes, language) }),
    ]
      .filter(Boolean)
      .join(" · ");
  const listed = state.candidates.some((drive) => drive.path === state.current);

  return (
    <div className="space-y-3">
      <div className="space-y-1">
        <p className="text-[0.875rem] font-medium leading-5 text-text-primary">{t("onbStoreTitle")}</p>
        <p className="text-[0.8125rem] leading-5 text-text-tertiary">
          {state.locked || busy ? t("onbStoreLocked") : t("onbStoreHint")}
        </p>
      </div>
      {state.locked || busy ? (
        <p className="break-all text-[0.8125rem] leading-5 text-text-secondary">{state.current}</p>
      ) : (
        <>
          <div role="radiogroup" aria-label={t("onbStoreTitle")} className="space-y-3">
            {!listed && <Choice selected onSelect={() => {}} title={state.current} />}
            {state.candidates.map((drive) => (
              <Choice
                key={drive.path}
                selected={drive.path === state.current}
                onSelect={() => onSelect(drive.path)}
                title={drive.path}
                marker={drive.recommended ? t("onbRecommended") : undefined}
              >
                <span className="text-[0.8125rem] leading-5 text-text-secondary tabular-nums">{details(drive)}</span>
              </Choice>
            ))}
          </div>
          <Button variant="secondary" onClick={onBrowse}>
            {t("onbStoreBrowse")}
          </Button>
        </>
      )}
      {error && (
        <p role="alert" className="text-[0.8125rem] leading-5 text-danger">
          {fill(t("onbStoreFailed"), { error })}
        </p>
      )}
    </div>
  );
}
