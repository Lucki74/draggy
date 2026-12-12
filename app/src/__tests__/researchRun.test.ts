import { describe, expect, it } from "vitest";
import { readPlan } from "../research/run";

describe("readPlan", () => {
  it("strips list markers, dedupes and caps by depth", () => {
    const plan = readPlan({ question: "Q", subQuestions: "1. a\n- b\n* a\n2) c\nd", depth: "quick" });
    expect(plan?.subQuestions).toEqual(["a", "b", "c"]);
    expect(plan?.depth).toBe("quick");
  });

  it("reads a short topic before each question and draws one when missing", () => {
    const plan = readPlan({ question: "Q", subQuestions: "1. Pricing | What does it cost?\nWhat are the main use cases of LLMs?" });
    expect(plan?.subQuestions).toEqual(["What does it cost?", "What are the main use cases of LLMs?"]);
    expect(plan?.topics).toEqual(["Pricing", "Main use"]);
  });

  it("falls back to standard depth, web source and the question itself", () => {
    const plan = readPlan({ question: "Q", subQuestions: [], depth: "huge", sources: "nope" });
    expect(plan).toEqual({ question: "Q", subQuestions: ["Q"], topics: ["Q"], depth: "standard", sources: ["web"] });
  });

  it("rejects an empty question", () => {
    expect(readPlan({ question: "  " })).toBeNull();
  });

  it("keeps known source kinds from a comma list", () => {
    expect(readPlan({ question: "Q", sources: "papers, wiki,bogus" })?.sources).toEqual(["papers", "wiki"]);
  });
});
