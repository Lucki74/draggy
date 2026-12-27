import SiteBadge from "./SiteBadge";
import { StepLine } from "./StepLine";
import { stepView } from "./stepView";
import { useRow } from "./transcriptView";
import { hostnameOf } from "../utils";
import type { ResearchRunView } from "../research/runView";
import type { SearchStep } from "../types";

/** A page read during research: how many notes it gave, the question they answer, and in verbose the quotes. */
export function ResearchReadRow({ step, run, t }: { step: SearchStep; run: ResearchRunView; t: (key: string) => string }) {
  const row = useRow("step");
  const url = step.retryUrl ?? "";
  const host = hostnameOf(url).replace(/^www\./i, "");
  const source = run.sources.find((entry) => entry.url === url);
  const notes = source ? run.notes.filter((note) => note.sourceId === source.id) : [];
  const live = !step.isComplete;
  const asked = notes.find((note) => note.subQuestion)?.subQuestion;
  const question = asked ? run.questions[asked - 1]?.text : undefined;
  const title = source && source.title !== source.url ? source.title : host || url;
  const meta = [
    notes.length > 0 ? t(notes.length === 1 ? "researchRunNotesOne" : "researchRunNotes").replace("{n}", String(notes.length)) : "",
    source?.oaProvider ? t("researchOaRescued").replace("{provider}", source.oaProvider) : "",
  ].filter(Boolean);
  const quotes = notes.length > 0 ? (
    <div className="flex flex-col gap-1.5 ps-[22px]">
      {notes.map((note) => (
        <blockquote
          key={note.id}
          className={`m-0 border-s-2 ps-2.5 text-[0.78125rem] leading-[1.125rem] ${note.verified === false ? "border-danger/60 text-text-tertiary" : "border-ok text-text-secondary"}`}
        >
          “{note.quote}”
          {note.verified === false && <span className="ms-1.5 text-[0.71875rem] text-danger">{t("researchQuoteMissing")}</span>}
        </blockquote>
      ))}
    </div>
  ) : null;

  return (
    <StepLine
      row={row}
      verb={
        <span className="flex items-center gap-[7px]">
          <SiteBadge hostname={host} small />
          <span className="swap" key={live ? "live" : "done"}>{stepView(step, t)?.name ?? t("researchStatusRead")}</span>
        </span>
      }
      target={title}
      repeatTarget
      meta={live ? undefined : meta.length > 0 ? meta.join(" · ") : undefined}
      active={live}
      hoverCaret
      time={question && !live ? <span className="ms-auto min-w-0 max-w-[38%] flex-none truncate ps-3 text-[0.75rem] text-text-tertiary">{question}</span> : undefined}
      details={quotes}
      t={t}
    />
  );
}
export default ResearchReadRow;
