// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import {
  SKILL_BODY_WARN_CHARS,
  diagnoseSkills,
  estimateTokens,
  readSkillUsage,
  recordSkillUsage,
} from "../skills/skillDoctor";
import { MAX_LISTED_SKILLS } from "../skills/skills";
import type { InstalledSkill } from "../types";

function makeSkill(overrides: Partial<InstalledSkill> & { id: string }): InstalledSkill {
  return {
    name: overrides.id,
    description: "Helpful specialized workflow instructions.",
    path: `/skills/${overrides.id}`,
    source: "user",
    enabled: true,
    modelInvocable: true,
    ...overrides,
  };
}

afterEach(() => {
  localStorage.clear();
});

describe("skillDoctor", () => {
  it("estimates tokens at roughly four characters per token", () => {
    expect(estimateTokens("")).toBe(0);
    expect(estimateTokens("abcd")).toBe(1);
    expect(estimateTokens("abcde")).toBe(2);
  });

  it("handles an empty skill list cleanly", () => {
    const summary = diagnoseSkills([]);
    expect(summary).toMatchObject({
      totalSkills: 0,
      enabledCount: 0,
      listedCount: 0,
      alwaysLoadedTokens: 0,
      overCapCount: 0,
      reports: [],
      issues: [],
    });
  });

  it("counts always-loaded prompt tokens and flags skills over MAX_LISTED_SKILLS", () => {
    const skills = Array.from({ length: MAX_LISTED_SKILLS + 3 }, (_, index) =>
      makeSkill({ id: `skill-${index}`, description: `Distinct instructions number ${index}.` }),
    );
    const summary = diagnoseSkills(skills);
    expect(summary.enabledCount).toBe(MAX_LISTED_SKILLS + 3);
    expect(summary.listedCount).toBe(MAX_LISTED_SKILLS);
    expect(summary.overCapCount).toBe(3);
    expect(summary.alwaysLoadedTokens).toBeGreaterThan(0);
  });

  it("detects duplicate names and similar descriptions without false positives on short blurbs", () => {
    const skills = [
      makeSkill({
        id: "review-a",
        name: "Code Review",
        description: "Review TypeScript pull requests checking security bugs regressions formatting",
      }),
      makeSkill({
        id: "review-b",
        name: "code review",
        description: "Review TypeScript pull requests checking security bugs style",
      }),
      makeSkill({ id: "short-a", name: "Notes", description: "Write notes quickly" }),
      makeSkill({ id: "short-b", name: "Memo", description: "Write notes clearly" }),
    ];
    const summary = diagnoseSkills(skills);
    const a = summary.reports.find((one) => one.id === "review-a")!;
    expect(a.issues.map((one) => one.kind)).toContain("duplicate-name");
    expect(a.issues.map((one) => one.kind)).toContain("similar-description");

    const shortA = summary.reports.find((one) => one.id === "short-a")!;
    expect(shortA.issues).toEqual([]);
  });

  it("flags empty descriptions, empty bodies and oversized bodies", () => {
    const skills = [
      makeSkill({ id: "no-desc", description: "   " }),
      makeSkill({ id: "empty-body", description: "Valid description here." }),
      makeSkill({ id: "huge-body", description: "Another valid description." }),
    ];
    const bodies = {
      "empty-body": "\n  \t",
      "huge-body": "a".repeat(SKILL_BODY_WARN_CHARS + 40),
    };
    const summary = diagnoseSkills(skills, bodies);
    expect(summary.reports.find((one) => one.id === "no-desc")!.issues.map((one) => one.kind)).toEqual(["empty-description"]);
    expect(summary.reports.find((one) => one.id === "empty-body")!.issues.map((one) => one.kind)).toEqual(["empty-body"]);
    const huge = summary.reports.find((one) => one.id === "huge-body")!;
    expect(huge.bodyChars).toBe(SKILL_BODY_WARN_CHARS + 40);
    expect(huge.bodyTokens).toBe(Math.ceil((SKILL_BODY_WARN_CHARS + 40) / 4));
    expect(huge.issues.map((one) => one.kind)).toEqual(["oversized-body"]);
  });

  it("persists and reads local usage counts without inventing missing usage", () => {
    expect(readSkillUsage()).toEqual({});
    recordSkillUsage("pdf", 1_000);
    recordSkillUsage("pdf", 2_000);
    expect(readSkillUsage()).toEqual({ pdf: { count: 2, lastUsedAt: 2_000 } });

    const summary = diagnoseSkills([makeSkill({ id: "pdf" }), makeSkill({ id: "docx" })], {}, readSkillUsage());
    expect(summary.reports.find((one) => one.id === "pdf")!.usageCount).toBe(2);
    expect(summary.reports.find((one) => one.id === "docx")!.usageCount).toBeNull();
  });
});
