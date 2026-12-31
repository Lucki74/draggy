import type { InstalledSkill } from "../types";
import { MAX_LISTED_SKILLS, skillsFor } from "./skills";

/** Above this many characters a loaded skill body takes ~2k+ tokens of context. */
export const SKILL_BODY_WARN_CHARS = 8_000;
/** Minimum normalized-token Jaccard overlap for two descriptions to count as overlapping. */
export const DESCRIPTION_OVERLAP_THRESHOLD = 0.5;
/** Avoid flagging very short descriptions that happen to share one or two common words. */
export const DESCRIPTION_OVERLAP_MIN_SHARED = 3;

const USAGE_KEY = "skill_usage_v1";

const STOPWORDS = new Set([
  "the", "and", "for", "with", "that", "this", "from", "when", "your", "into",
  "are", "you", "can", "use", "using", "used", "will", "about", "over", "each",
  "all", "any", "not", "but", "how", "what", "which", "who", "more", "than",
  "then", "also", "only", "its", "their", "them", "they", "have", "has", "was",
  "were", "been", "being", "does", "did", "done", "file", "files", "user", "task",
]);

export type SkillIssueKind =
  | "duplicate-name"
  | "similar-description"
  | "empty-description"
  | "empty-body"
  | "oversized-body";

export interface SkillIssue {
  kind: SkillIssueKind;
  skillId: string;
  relatedId?: string;
  similarity?: number;
  tokens?: number;
}

export interface SkillUsageEntry {
  count: number;
  lastUsedAt: number;
}

export type SkillUsageMap = Record<string, SkillUsageEntry>;

export interface SkillReport {
  id: string;
  name: string;
  source: InstalledSkill["source"];
  enabled: boolean;
  modelInvocable: boolean;
  descriptionChars: number;
  descriptionTokens: number;
  bodyChars: number | null;
  bodyTokens: number | null;
  usageCount: number | null;
  lastUsedAt: number | null;
  issues: SkillIssue[];
}

export interface SkillDoctorSummary {
  totalSkills: number;
  enabledCount: number;
  listedCount: number;
  alwaysLoadedTokens: number;
  overCapCount: number;
  reports: SkillReport[];
  issues: SkillIssue[];
}

/** Rough token estimate matching the ~4 chars/token heuristic used for context previews. */
export function estimateTokens(text: string): number {
  return Math.ceil(text.length / 4);
}

/** The prompt line `describeSkills` emits for one skill. */
function promptLine(skill: InstalledSkill): string {
  return skill.name === skill.id
    ? `- ${skill.id}: ${skill.description}`
    : `- ${skill.id}: ${skill.name}. ${skill.description}`;
}

function keywords(text: string): Set<string> {
  const words = text
    .toLowerCase()
    .split(/[^\p{L}\p{N}]+/u)
    .filter((word) => word.length >= 3 && !STOPWORDS.has(word));
  return new Set(words);
}

/** False for a Chat-only and a Code-only skill: no turn lists both. */
function offeredTogether(left: InstalledSkill, right: InstalledSkill): boolean {
  const a = left.surface ?? "both";
  const b = right.surface ?? "both";
  return a === "both" || b === "both" || a === b;
}

function descriptionOverlap(left: Set<string>, right: Set<string>): { shared: number; score: number } {
  if (left.size === 0 || right.size === 0) return { shared: 0, score: 0 };
  let shared = 0;
  for (const word of left) {
    if (right.has(word)) shared += 1;
  }
  const union = left.size + right.size - shared;
  return { shared, score: union > 0 ? shared / union : 0 };
}

export function readSkillUsage(): SkillUsageMap {
  try {
    const raw = localStorage.getItem(USAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const out: SkillUsageMap = {};
    for (const [id, entry] of Object.entries(parsed)) {
      if (!entry || typeof entry !== "object") continue;
      const { count, lastUsedAt } = entry as Partial<SkillUsageEntry>;
      if (typeof count === "number" && Number.isFinite(count) && count >= 0 && typeof lastUsedAt === "number" && Number.isFinite(lastUsedAt)) {
        out[id] = { count: Math.floor(count), lastUsedAt };
      }
    }
    return out;
  } catch {
    // silent-ok: an unreadable count shows as no usage recorded.
    return {};
  }
}

export function recordSkillUsage(skillId: string, now = Date.now()): void {
  try {
    const current = readSkillUsage();
    const prev = current[skillId];
    current[skillId] = { count: (prev?.count ?? 0) + 1, lastUsedAt: now };
    localStorage.setItem(USAGE_KEY, JSON.stringify(current));
  } catch {
    // silent-ok: storage may be unavailable, and a lost count must not break the skill call.
  }
}

/** Computes context cost, usage status and overlap/health findings for a list of skills. */
export function diagnoseSkills(
  skills: InstalledSkill[],
  bodies: Record<string, string> = {},
  usage: SkillUsageMap = {},
): SkillDoctorSummary {
  const enabledCount = skills.filter((skill) => skill.enabled !== false).length;
  // Chat and Code each get their own list, so the figures are those of the longer one.
  const [chat, code] = (["chat", "code"] as const).map((surface) =>
    skillsFor(skills, surface).filter((skill) => skill.modelInvocable !== false),
  );
  const invocable = code.length > chat.length ? code : chat;
  const listed = invocable.slice(0, MAX_LISTED_SKILLS);
  const overCapCount = Math.max(0, invocable.length - MAX_LISTED_SKILLS);
  const alwaysLoadedChars = listed.reduce((sum, skill) => sum + promptLine(skill).length + 1, 0);
  const alwaysLoadedTokens = estimateTokens("x".repeat(alwaysLoadedChars));

  const issuesById = new Map<string, SkillIssue[]>();
  const addIssue = (issue: SkillIssue) => {
    const bucket = issuesById.get(issue.skillId) ?? [];
    bucket.push(issue);
    issuesById.set(issue.skillId, bucket);
  };

  const nameGroups = new Map<string, InstalledSkill[]>();
  const tokenSets = new Map<string, Set<string>>();

  for (const skill of skills) {
    const normName = skill.name.trim().toLowerCase();
    // A switched-off skill cannot be confused with another.
    if (normName && skill.enabled !== false) {
      const group = nameGroups.get(normName) ?? [];
      group.push(skill);
      nameGroups.set(normName, group);
    }
    if (!skill.description.trim()) {
      addIssue({ kind: "empty-description", skillId: skill.id });
    } else if (skill.enabled !== false) {
      tokenSets.set(skill.id, keywords(skill.description));
    }

    if (Object.prototype.hasOwnProperty.call(bodies, skill.id)) {
      const body = bodies[skill.id] ?? "";
      if (!body.trim()) {
        addIssue({ kind: "empty-body", skillId: skill.id });
      } else if (body.length > SKILL_BODY_WARN_CHARS) {
        addIssue({ kind: "oversized-body", skillId: skill.id, tokens: estimateTokens(body) });
      }
    }
  }

  for (const group of nameGroups.values()) {
    if (group.length < 2) continue;
    for (const skill of group) {
      const other = group.find((candidate) => candidate.id !== skill.id && offeredTogether(skill, candidate));
      if (other) addIssue({ kind: "duplicate-name", skillId: skill.id, relatedId: other.id });
    }
  }

  for (let i = 0; i < skills.length; i += 1) {
    const left = skills[i];
    const leftWords = tokenSets.get(left.id);
    if (!leftWords) continue;
    for (let j = i + 1; j < skills.length; j += 1) {
      const right = skills[j];
      const rightWords = tokenSets.get(right.id);
      if (!rightWords || !offeredTogether(left, right)) continue;
      const { shared, score } = descriptionOverlap(leftWords, rightWords);
      if (shared >= DESCRIPTION_OVERLAP_MIN_SHARED && score >= DESCRIPTION_OVERLAP_THRESHOLD) {
        const similarity = Math.round(score * 100);
        addIssue({ kind: "similar-description", skillId: left.id, relatedId: right.id, similarity });
        addIssue({ kind: "similar-description", skillId: right.id, relatedId: left.id, similarity });
      }
    }
  }

  const allIssues: SkillIssue[] = [];
  const reports: SkillReport[] = skills.map((skill) => {
    const line = promptLine(skill);
    const hasBody = Object.prototype.hasOwnProperty.call(bodies, skill.id);
    const bodyText = hasBody ? (bodies[skill.id] ?? "") : null;
    const skillIssues = issuesById.get(skill.id) ?? [];
    allIssues.push(...skillIssues);
    const entry = usage[skill.id];
    return {
      id: skill.id,
      name: skill.name,
      source: skill.source,
      enabled: skill.enabled !== false,
      modelInvocable: skill.modelInvocable !== false,
      descriptionChars: line.length,
      descriptionTokens: estimateTokens(line),
      bodyChars: bodyText === null ? null : bodyText.length,
      bodyTokens: bodyText === null ? null : estimateTokens(bodyText),
      usageCount: entry ? entry.count : null,
      lastUsedAt: entry ? entry.lastUsedAt : null,
      issues: skillIssues,
    };
  });

  reports.sort(
    (a, b) =>
      b.issues.length - a.issues.length ||
      b.descriptionTokens - a.descriptionTokens ||
      a.name.localeCompare(b.name, undefined, { sensitivity: "base", numeric: true }),
  );

  return {
    totalSkills: skills.length,
    enabledCount,
    listedCount: listed.length,
    alwaysLoadedTokens,
    overCapCount,
    reports,
    issues: allIssues,
  };
}
