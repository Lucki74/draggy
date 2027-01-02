import { useState } from "react";
import { Button, Dialog, IconButton } from "../ui";
import ModelChoices from "../providers/ModelChoices";
import { CitedPagesContext, pagesOf } from "../chat/citationContext";
import StreamingMarkdown from "../chat/StreamingMarkdown";
import { MetricsFooter } from "../chat/TurnActions";
import { MAX_COMPARED } from "./startCompare";
import type { CompareEntry } from "./startCompare";
import type { ChatSession } from "../types";
import { useLiveSession } from "../app/liveSessions";
import { logSwallow } from "../logger";
import { useUnfinished } from "../reload/unfinished";

interface CompareViewProps {
  /** The chats being compared, or null while models are being picked. */
  entries: CompareEntry[] | null;
  getSession: (chatId: string) => ChatSession | undefined;
  label: (model: string) => string;
  t: (key: string) => string;
  /** The source chat is still replying, and a compare would copy its half-written answer. */
  busy: boolean;
  onStart: (models: string[], prompt: string) => Promise<void>;
  onStop: (chatId: string) => void;
  onContinue: (entry: CompareEntry) => void;
  onClose: () => void;
}

// Spelled out so Tailwind finds each class; a narrow window stacks the columns, a wide one shows them all.
const WIDE_COLUMNS: Record<number, string> = { 3: "lg:grid-cols-3", 4: "lg:grid-cols-4" };

/** One prompt to several models: pick them, then read the answers side by side. */
export function CompareView({ entries, getSession, label, t, busy, onStart, onStop, onContinue, onClose }: CompareViewProps) {
  const [models, setModels] = useState<string[]>([]);
  const [prompt, setPrompt] = useState("");
  // Starting waits on the provider list, and a second click would start a second set of chats.
  const [starting, setStarting] = useState(false);
  // Every model picked that runs in the cloud, so the bill can be mentioned before it is run up.
  const [cloud, setCloud] = useState<string[]>([]);
  const toggle = (name: string, isCloud: boolean) => {
    setModels((now) => (now.includes(name) ? now.filter((one) => one !== name) : now.length < MAX_COMPARED ? [...now, name] : now));
    if (isCloud) setCloud((now) => (now.includes(name) ? now : [...now, name]));
  };
  const billed = models.filter((name) => cloud.includes(name)).length > 1;
  useUnfinished("text", !entries && prompt.trim().length > 0);
  const ready = models.length >= 2 && prompt.trim().length > 0;

  return (
    <Dialog open onClose={onClose} title={t("compareModels")} closeLabel={t("closeDialog")} width={entries ? 1200 : 440}>
      {entries ? (
        <div className={`grid grid-cols-1 gap-3 md:grid-cols-2 ${WIDE_COLUMNS[entries.length] ?? ""}`}>
          {entries.map((entry) => (
            <CompareColumn key={entry.chatId} entry={entry} session={getSession(entry.chatId)} label={label} t={t} onStop={onStop} onContinue={onContinue} />
          ))}
        </div>
      ) : (
        <div className="flex flex-col gap-3">
          <p className="text-[0.8125rem] text-text-secondary">{t("comparePickModels")}</p>
          <ModelChoices open model={models} onPick={toggle} t={t} />
          {billed && <p className="text-[0.75rem] text-text-secondary">{t("compareBilled")}</p>}
          <textarea
            value={prompt}
            onChange={(event) => setPrompt(event.target.value)}
            aria-label={t("comparePrompt")}
            placeholder={t("comparePrompt")}
            rows={3}
            className="w-full resize-none rounded-sm bg-surface-base px-2 py-1.5 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] outline-none focus:ring-2 focus:ring-focus"
          />
          <div className="flex items-center justify-end gap-3">
            {busy && <p className="text-[0.75rem] text-text-secondary">{t("compareBusy")}</p>}
            <Button
              disabled={!ready || starting || busy}
              onClick={() => {
                setStarting(true);
                onStart(models, prompt.trim()).catch((error) => {
                  logSwallow("compare", error, "the button works again so the user can retry");
                  setStarting(false);
                });
              }}
            >
              {t("compareStart").replace("{count}", String(models.length))}
            </Button>
          </div>
        </div>
      )}
    </Dialog>
  );
}

function CompareColumn({
  entry,
  session,
  label,
  t,
  onStop,
  onContinue,
}: {
  entry: CompareEntry;
  session: ChatSession | undefined;
  label: (model: string) => string;
  t: (key: string) => string;
  onStop: (chatId: string) => void;
  onContinue: (entry: CompareEntry) => void;
}) {
  const reply = useLiveSession(session)?.messages.at(-1);
  const answer = reply?.role === "assistant" ? reply.textContent || reply.content || "" : "";
  const running = Boolean(session?.isGenerating);
  // A queued or loading reply has no text yet, only the step saying why.
  const waiting = running && !answer ? reply?.steps?.at(-1)?.content : undefined;
  const metrics = reply?.role === "assistant" ? reply.metrics : null;

  return (
    <section aria-label={label(entry.model)} className="flex min-w-0 flex-col gap-2 rounded-md border border-rule p-3">
      <header className="flex items-center gap-2">
        <h3 className="flex-1 truncate text-[0.8125rem] font-semibold text-text-primary">{label(entry.model)}</h3>
        {metrics && <span className="text-[0.75rem] tabular-nums text-text-secondary">{(metrics.totalMs / 1000).toFixed(1)}s</span>}
        {running && <IconButton name="stop" label={t("stopGenerating")} size="sm" onClick={() => onStop(entry.chatId)} />}
      </header>
      <div className="max-h-[55vh] min-h-24 overflow-y-auto text-[0.8125rem] text-text-primary">
        {answer ? <CitedPagesContext.Provider value={pagesOf(reply?.steps ?? [])}><StreamingMarkdown source={answer} streaming={running} animateOnMount={false} /></CitedPagesContext.Provider> : <p className="text-text-secondary">{waiting ?? (reply?.stopped ? t("compareStopped") : "")}</p>}
      </div>
      {metrics && <MetricsFooter metrics={metrics} t={t} />}
      <Button variant="secondary" size="dense" disabled={running} onClick={() => onContinue(entry)}>
        {t("compareContinue")}
      </Button>
    </section>
  );
}
