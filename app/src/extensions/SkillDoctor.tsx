import { useEffect, useMemo, useState } from "react";
import { Button } from "../ui/Button";
import { Icon } from "../ui/icons/Icon";
import {
  diagnoseSkills,
  readSkillUsage,
  type SkillDoctorSummary,
  type SkillIssue,
} from "../skills/skillDoctor";
import { MAX_LISTED_SKILLS } from "../skills/skills";
import { swallowed } from "../logger";
import type { InstalledSkill } from "../types";

interface SkillDoctorProps {
  id: string;
  skills: InstalledSkill[];
  workspaceId?: string;
  t: (key: string) => string;
}

function issueLabel(issue: SkillIssue, nameOf: (id: string) => string, t: (key: string) => string): string {
  switch (issue.kind) {
    case "duplicate-name":
      return t("skillDoctorDuplicateName").replace("{other}", issue.relatedId ? nameOf(issue.relatedId) : "");
    case "similar-description":
      return t("skillDoctorOverlap")
        .replace("{other}", issue.relatedId ? nameOf(issue.relatedId) : "")
        .replace("{percent}", String(issue.similarity ?? 0));
    case "empty-description":
      return t("skillDoctorEmptyDescription");
    case "empty-body":
      return t("skillDoctorEmptyBody");
    case "oversized-body":
      return t("skillDoctorLargeBody").replace("{tokens}", String(issue.tokens ?? 0));
  }
}

/** Compact diagnostics panel inside the Skills tab: context cost, usage status and overlaps. */
export function SkillDoctor({ id, skills, workspaceId, t }: SkillDoctorProps) {
  const [bodies, setBodies] = useState<Record<string, string>>({});
  const [readingBodies, setReadingBodies] = useState(false);

  const usage = useMemo(() => readSkillUsage(), []);
  const fallbackSummary = useMemo(() => diagnoseSkills(skills, bodies, usage), [skills, bodies, usage]);
  const [coreSummary, setCoreSummary] = useState<SkillDoctorSummary | null>(null);
  const diagnose = window.draggy?.skills?.diagnose;
  useEffect(() => {
    if (!diagnose) return;
    let live = true;
    void diagnose(skills, bodies, usage)
      .then((result) => {
        if (live && result?.success && result.summary) setCoreSummary(result.summary);
      })
      .catch(swallowed("extensions", "falls back to local skill diagnosis"));
    return () => {
      live = false;
    };
  }, [diagnose, skills, bodies, usage]);
  const summary = diagnose ? (coreSummary ?? fallbackSummary) : fallbackSummary;
  const nameOf = (skillId: string) => skills.find((one) => one.id === skillId)?.name ?? skillId;

  const readAllBodies = async () => {
    const api = window.draggy?.skills;
    if (!api || readingBodies) return;
    setReadingBodies(true);
    const next: Record<string, string> = {};
    try {
      await Promise.all(
        skills.map(async (skill) => {
          const result = await api
            .read(workspaceId || "default", skill.id)
            .catch(swallowed("extensions", "the main process already logged this call"));
          if (result?.success && result.skill) next[skill.id] = result.skill.body;
        }),
      );
      setBodies((prev) => ({ ...prev, ...next }));
    } finally {
      setReadingBodies(false);
    }
  };

  return (
    <section
      id={id}
      role="region"
      aria-label={t("skillDoctorTitle")}
      className="space-y-3 rounded-md bg-surface-raised/50 p-3 shadow-[inset_0_0_0_1px_var(--rule-subtle)]"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="space-y-0.5">
          <h3 className="text-[0.8125rem] font-medium text-text-primary">{t("skillDoctorTitle")}</h3>
          <p className="text-[0.75rem] tabular-nums text-text-secondary">
            {t("skillDoctorSummary")
              .replace("{tokens}", String(summary.alwaysLoadedTokens))
              .replace("{listed}", String(summary.listedCount))
              .replace("{enabled}", String(summary.enabledCount))}
          </p>
        </div>
        {skills.length > 0 && (
          <Button
            variant="secondary"
            size="dense"
            disabled={readingBodies}
            icon={<Icon name="file-text" size={14} />}
            onClick={() => void readAllBodies()}
          >
            {readingBodies ? t("loading") : t("skillDoctorReadBodies")}
          </Button>
        )}
      </div>

      {summary.overCapCount > 0 && (
        <p className="rounded-sm bg-surface-base px-2.5 py-1.5 text-[0.75rem] text-warning shadow-[inset_0_0_0_1px_var(--rule-control)]">
          {t("skillDoctorOverCap")
            .replace("{count}", String(summary.overCapCount))
            .replace("{cap}", String(MAX_LISTED_SKILLS))}
        </p>
      )}

      {summary.totalSkills === 0 ? (
        <p className="text-[0.75rem] text-text-secondary">{t("noSkillsYet")}</p>
      ) : (
        <div className="divide-y divide-rule rounded-sm bg-surface-base shadow-[inset_0_0_0_1px_var(--rule-control)]">
          {summary.reports.map((report) => (
            <div key={report.id} className="space-y-1 px-3 py-2 text-[0.75rem]">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="font-medium text-text-primary">{report.name}</span>
                <div className="flex flex-wrap items-center gap-3 tabular-nums text-text-secondary">
                  <span>
                    {t("skillDoctorPromptTokens").replace("{tokens}", String(report.descriptionTokens))}
                  </span>
                  {report.bodyTokens !== null && (
                    <span>
                      {t("skillDoctorBodyTokens").replace("{tokens}", String(report.bodyTokens))}
                    </span>
                  )}
                  <span className="text-text-tertiary">
                    {report.usageCount === null
                      ? t("skillDoctorNoUsage")
                      : t("skillDoctorUsageCount").replace("{count}", String(report.usageCount))}
                  </span>
                </div>
              </div>
              {report.issues.length > 0 && (
                <ul className="flex flex-wrap gap-1.5 pt-0.5">
                  {report.issues.map((issue, index) => (
                    <li
                      key={`${issue.kind}-${issue.relatedId ?? index}`}
                      className="rounded-xs bg-surface-raised px-1.5 py-0.5 text-[0.6875rem] text-warning shadow-[inset_0_0_0_1px_var(--rule-control)]"
                    >
                      {issueLabel(issue, nameOf, t)}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          ))}
        </div>
      )}

      {summary.totalSkills > 0 && summary.issues.length === 0 && (
        <p className="text-[0.75rem] text-text-tertiary">{t("skillDoctorHealthy")}</p>
      )}
    </section>
  );
}
