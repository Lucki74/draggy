import { useEffect, useState } from "react";
import { swallowed } from "../logger";
import { fill } from "../onboarding/text";
import { Button, Dialog } from "../ui";
import { IconButton } from "../ui/IconButton";
import { writeLocalStorage } from "../utils";

const TEXTS = {
  providers: "providersSetAside",
  mcp: "mcpSetAside",
  settings: "settingsSetAside",
  projects: "projectsSetAside",
  apiServer: "apiServerSetAside",
  skills: "skillsSetAside",
};

type List = keyof typeof TEXTS;

/** Where a damaged list is kept, or "" once that was dismissed under `seenKey`. Read again each time `after` changes. */
function useSetAside(list: List, seenKey: string, after?: unknown): [string, () => void] {
  const [kept, setKept] = useState("");
  const [seen, setSeen] = useState(() => localStorage.getItem(seenKey));

  useEffect(() => {
    let live = true;
    Promise.resolve(window.draggy?.db?.setAside?.())
      .then((files) => live && setKept(files?.[list]?.join(", ") ?? ""))
      .catch(swallowed("settings", "the main process already logged this call"));
    return () => {
      live = false;
    };
  }, [list, after]);

  const dismiss = () => {
    writeLocalStorage(seenKey, kept);
    setSeen(kept);
  };
  return [kept === seen ? "" : kept, dismiss];
}

/** Says where a damaged list is kept, until it is dismissed. */
export function SetAsideNotice({ list, after, t }: { list: List; after?: unknown; t: (key: string) => string }) {
  const [kept, dismiss] = useSetAside(list, `draggy_set_aside_${list}`, after);
  if (!kept) return null;
  return (
    <div role="status" className="mb-3 flex items-start gap-2 px-1">
      <p className="min-w-0 flex-1 break-words text-[0.8125rem] text-text-secondary">{fill(t(TEXTS[list]), { path: kept })}</p>
      <IconButton name="x" size="sm" label={t("dismiss")} onClick={dismiss} />
    </div>
  );
}

/** Said once as the app opens: the defaults hold no permission rule and no hook, so Draggy asks less than before. */
export function SettingsSetAsideDialog({ t }: { t: (key: string) => string }) {
  const [kept, dismiss] = useSetAside("settings", "draggy_set_aside_settings_start");
  if (!kept) return null;
  return (
    <Dialog open onClose={dismiss} title={t("settingsSetAsideTitle")} closeLabel={t("closeDialog")} actions={<Button data-autofocus onClick={dismiss}>{t("onbContinue")}</Button>}>
      <p className="text-[0.875rem] leading-5 wrap-anywhere text-text-secondary">{fill(t("settingsSetAside"), { path: kept })}</p>
    </Dialog>
  );
}
