// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { Dock } from "../ui/dock/Dock";
import { translations } from "../translations";
import type { DockLayout } from "../app/dockLayout";

/** The Browser tab in the dock carries a dot while the agent browses, and a warning dot while it waits on the user. */

afterEach(cleanup);

const text = (key: string) => translations.en[key] || key;

const layout: DockLayout = { panes: ["diff", "browser"], active: "diff", width: 450, file: null, split: null };

function renderDock(paneBadges?: Partial<Record<"browser", "ember" | "warn">>) {
  render(
    <Dock
      layout={layout}
      width={450}
      t={text}
      renderPane={() => null}
      onSelectPane={() => {}}
      onClosePane={() => {}}
      onMovePane={() => {}}
      paneTitles={{ browser: text("browser"), diff: text("diffPane") }}
      paneBadges={paneBadges}
    />,
  );
  return screen.getByRole("tab", { name: new RegExp(text("browser")) });
}

describe("the dock's Browser tab", () => {
  it("has no dot while the agent is idle", () => {
    expect(renderDock().querySelector("[data-badge]")).toBeNull();
  });

  it("shows the ember dot while the agent browses", () => {
    expect(renderDock({ browser: "ember" }).querySelector("[data-badge]")?.getAttribute("data-badge")).toBe("ember");
  });

  it("shows the warning dot while the agent needs the user", () => {
    const dot = renderDock({ browser: "warn" }).querySelector("[data-badge]");
    expect(dot?.getAttribute("data-badge")).toBe("warn");
    expect(dot?.className).toContain("bg-warn");
  });

  it("leaves the other tabs alone", () => {
    renderDock({ browser: "ember" });
    expect(screen.getByRole("tab", { name: new RegExp(text("diffPane")) }).querySelector("[data-badge]")).toBeNull();
  });
});
