import { useEffect, useState } from "react";
import { Button } from "./ui";
import { swallowed } from "./logger";

type Translate = (key: string) => string;

/** Shown once after a run that ended without a clean quit, with a way to the diagnostics export. */
export function CrashNotice({ t, onExport }: { t: Translate; onExport: () => void }) {
  const [visible, setVisible] = useState(false);

  useEffect(() => {
    window.draggy?.diagnostics
      ?.crashNotice()
      .then((result) => setVisible(Boolean(result?.show)))
      .catch(swallowed("lifecycle", "the notice is optional"));
  }, []);

  if (!visible) return null;
  return (
    <div role="status" className="flex flex-shrink-0 items-center gap-3 border-b border-rule bg-surface-base px-4 py-2 text-[0.8125rem] leading-5 text-text-primary">
      <p className="min-w-0 flex-1">{t("diagCrashNotice")}</p>
      <div className="flex flex-shrink-0 gap-2">
        <Button variant="ghost" size="dense" onClick={() => setVisible(false)}>
          {t("dismiss")}
        </Button>
        <Button
          variant="secondary"
          size="dense"
          onClick={() => {
            setVisible(false);
            onExport();
          }}
        >
          {t("diagExport")}
        </Button>
      </div>
    </div>
  );
}
