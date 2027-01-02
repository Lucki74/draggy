import { useEffect, useState } from "react";
import { swallowed } from "../logger";
import { fill } from "../onboarding/text";
import { IconButton } from "../ui/IconButton";
import { writeLocalStorage } from "../utils";

const TEXTS = { providers: "providersSetAside", mcp: "mcpSetAside" };

/** Says where a damaged list is kept, until it is dismissed. Read again each time `after` changes. */
export function SetAsideNotice({ list, after, t }: { list: keyof typeof TEXTS; after?: unknown; t: (key: string) => string }) {
  const seenKey = `draggy_set_aside_${list}`;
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

  if (!kept || kept === seen) return null;
  const dismiss = () => {
    writeLocalStorage(seenKey, kept);
    setSeen(kept);
  };
  return (
    <div role="status" className="mb-3 flex items-start gap-2 px-1">
      <p className="min-w-0 flex-1 break-words text-[0.8125rem] text-text-secondary">{fill(t(TEXTS[list]), { path: kept })}</p>
      <IconButton name="x" size="sm" label={t("dismiss")} onClick={dismiss} />
    </div>
  );
}
