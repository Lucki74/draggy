// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { WorkBlock } from "../chat/WorkBlock";
import { OpenOutsideContext, openFileProblem } from "../chat/openFileContext";
import { translate } from "../i18n";
import type { SearchStep } from "../types";

/** Open hands the path to the app's opener, and an Open that did nothing says why, naming only the file. */

const t = (key: string) => translate("en", key);

afterEach(cleanup);

describe("the notice for an Open that did nothing", () => {
  it("names the file and the reason", () => {
    expect(openFileProblem(t, "/home/me/project/notes.txt", { success: false, reason: "missing" })).toBe(
      "notes.txt is no longer there.",
    );
    expect(openFileProblem(t, "C:\\elsewhere\\secret.txt", { success: false, reason: "refused" })).toBe(
      t("openFileRefused").replace("{name}", "secret.txt"),
    );
    expect(openFileProblem(t, "/p/pipe", { success: false, reason: "notFile" })).toContain("pipe");
    expect(openFileProblem(t, "/p/a.txt", { success: false, reason: "failed", error: "no handler" })).toBe(
      "Your system could not open a.txt.",
    );
  });

  it("says nothing when the file opened or was shown", () => {
    expect(openFileProblem(t, "/p/a.txt", { success: true, revealed: false })).toBeNull();
    expect(openFileProblem(t, "/p/run.sh", { success: true, revealed: true })).toBeNull();
    expect(openFileProblem(t, "/p/a.txt", undefined)).toBeNull();
  });

  it("drops direction marks, so a name cannot read as another one", () => {
    const shown = openFileProblem(t, "/p/invoice\u202Etxt.exe", { success: false, reason: "refused" });
    expect(shown).toContain("invoicetxt.exe");
    expect(shown).not.toContain("\u202E");
  });

  it("keeps dollar signs in the name as written", () => {
    expect(openFileProblem(t, "/p/a$`b.txt", { success: false, reason: "failed" })).toBe("Your system could not open a$`b.txt.");
    expect(openFileProblem(t, "/p/$&.txt", { success: false, reason: "failed" })).toBe("Your system could not open $&.txt.");
  });

  it("drops line separators and never cuts a character in half", () => {
    const shown = openFileProblem(t, "/p/a\u2028b\u2029c.txt", { success: false, reason: "failed" });
    expect(shown).toBe("Your system could not open abc.txt.");
    const long = openFileProblem(t, `/p/${"a".repeat(78)}😀😀.txt`, { success: false, reason: "failed" }) ?? "";
    expect(long).not.toMatch(/[\uD800-\uDBFF](?![\uDC00-\uDFFF])/);
  });
});

describe("the Open button on a written file", () => {
  it("goes through the app's opener", () => {
    const openOutside = vi.fn();
    const step: SearchStep = {
      id: "s1",
      type: "create_file",
      content: "Created **notes.txt**",
      isComplete: true,
      filename: "notes.txt",
      filepath: "/home/me/project/notes.txt",
    };
    render(
      <OpenOutsideContext.Provider value={openOutside}>
        <WorkBlock step={step} t={t} />
      </OpenOutsideContext.Provider>,
    );

    fireEvent.click(screen.getByRole("button", { name: t("openFile") }));

    expect(openOutside).toHaveBeenCalledWith("/home/me/project/notes.txt");
  });
});
