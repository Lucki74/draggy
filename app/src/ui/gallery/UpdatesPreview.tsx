import { UpdatesView } from "../../settings/UpdatesPage";
import { translations } from "../../translations";
import type { UpdaterState } from "../../types";

const t = (key: string) => translations.en[key] || key;
const noop = () => {};

const at = (daysAgo: number, hours: number, minutes: number) => {
  const when = new Date();
  when.setDate(when.getDate() - daysAgo);
  when.setHours(hours, minutes, 0, 0);
  return when.getTime();
};

const NOTES = `**Updates**

- Compare models side by side: one prompt, two answers next to each other.
- Zoom the window with Ctrl plus and Ctrl minus.
- MCP tools load when the model asks for them, so many servers no longer fill the context.
- Add files takes videos, which play in a square tile.

**Fixes**

- Escape on an open image closes the image and no longer stops the agent.
- A message queued during a turn gets the reply it waited for.`;

const base: UpdaterState = { status: "current", version: null, percent: 0, notes: null, checkedAt: at(0, 14, 32) };

/** The six states of the concept, on fake values, in the settings page's own content column. */
const STATES: [string, UpdaterState, boolean][] = [
  ["current", base, true],
  ["checking", { ...base, status: "checking", checkedAt: at(0, 8, 32) }, true],
  [
    "available",
    { ...base, status: "available", version: "3.0.19", notes: NOTES, releasedAt: at(0, 9, 0), size: 190_000_000 },
    true,
  ],
  ["engine", { ...base, engine: "b11203" }, true],
  ["engine-failed", { ...base, engine: "b11203", engineFailed: true }, true],
  ["failed", { ...base, status: "error", failed: "check", reason: "timeout", checkedAt: at(0, 8, 32) }, true],
  ["offline", { ...base, checkedAt: at(1, 22, 40) }, false],
];

export function UpdatesPreview() {
  return (
    <div className="flex flex-wrap gap-6">
      {STATES.map(([name, state, online]) => (
        <div key={name} data-gallery={`updates-${name}`} className="h-[760px] w-[968px] overflow-y-auto bg-surface-canvas">
          <div className="mx-auto max-w-[720px] px-8 py-8">
            <UpdatesView
              state={state}
              online={online}
              version="3.0.18"
              engine={{ tag: "b11146", runner: "vulkan" }}
              image={{ name: "trixie-20261130", suite: "trixie" }}
              autoUpdate
              t={t}
              onAutoUpdate={noop}
              onCheck={noop}
              onInstall={noop}
            />
          </div>
        </div>
      ))}
    </div>
  );
}
