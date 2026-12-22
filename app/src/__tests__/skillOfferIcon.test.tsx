// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import TurnActions from "../chat/TurnActions";

afterEach(cleanup);

const base = {
  idx: 1,
  text: "done",
  isGenerating: false,
  isLast: false,
  copiedIndex: null,
  copyToClipboard: () => {},
  onRegenerate: () => {},
  onSwitchVersion: () => {},
  totalVersions: 1,
  currentVersionIndex: 0,
  showMetrics: false,
  t: (key: string) => key,
};

describe("skill offer icon", () => {
  it("shows a draft skill button under the reply when an offer follows it", () => {
    const onDraftSkill = vi.fn();
    render(<TurnActions {...base} onDraftSkill={onDraftSkill} />);
    fireEvent.click(screen.getByRole("button", { name: "skillOfferDraft" }));
    expect(onDraftSkill).toHaveBeenCalledOnce();
  });

  it("has no draft skill button without an offer", () => {
    render(<TurnActions {...base} />);
    expect(screen.queryByRole("button", { name: "skillOfferDraft" })).toBeNull();
  });
});
