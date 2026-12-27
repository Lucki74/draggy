import MessageItem from "../../chat/MessageItem";
import { defaultSettings } from "../../app/settings";
import type { Message, SearchStep } from "../../types";

const THOUGHT = `The question is whether the bike counters show fewer trips on rainy days, so I need two things: the daily counts and the rainfall for the same days.

The counts are in the spreadsheet. The weather office publishes rainfall by day, so I should look for its download page first and check which years it covers.

One trap is weekends. Fewer people ride to work on a Saturday, and if it happens to rain more on weekends in this sample, the rain would get the blame. I should compare weekdays with weekdays.

Another is the season. January is both wetter and colder than June. Comparing each rainy day with the dry days of the same month takes most of that out.

The counter on the bridge was broken for eleven days in March. Those days read zero, which is not the same as nobody riding, so they have to go before I average anything.

Then I can say how many trips a rainy weekday loses, and give the range rather than one number, since there are only about forty rainy weekdays in the file.`;

const PAGES = ["Daily rainfall, all stations", "How rainfall is measured", "Open data licence", "Station list and gaps", "Rain days per month since 1990", "Download the daily series", "Corrections to the 2025 series", "Weather and cycling: a review"];

const OUTPUT = [
  "month      dry days   rainy days   difference",
  ...["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"].flatMap((month, index) => [
    `${month.padEnd(11)}${String(1840 + index * 61).padEnd(11)}${String(1410 + index * 48).padEnd(13)}-${23 - (index % 5)}%`,
    `  kept ${18 + (index % 4)} weekdays, left out ${index === 2 ? 11 : 0}`,
  ]),
  "All months: 22% fewer trips on rainy weekdays (between 17% and 27%)",
].join("\n");

const STEPS: SearchStep[] = [
  { id: "s-think", type: "thinking", content: THOUGHT, isComplete: true, thoughtTime: 12 },
  { id: "s-text", type: "text", content: "I'll compare weekdays only, so weekends don't distort the result. First I need the rainfall for the same days.", isComplete: true },
  {
    id: "s-search",
    type: "results",
    content: "Found 8 results for **daily rainfall by station**",
    isComplete: true,
    results: PAGES.map((title, index) => ({ title, url: `https://example.org/weather/${index}`, snippet: "" })),
  },
  { id: "s-run", type: "command", content: "Ran `python compare_days.py --weekdays --by month`", isComplete: true, stdout: OUTPUT },
  { id: "s-again", type: "thinking", content: "March is short by eleven days because the bridge counter was broken. I should check that file before I trust the month.", isComplete: true, thoughtTime: 5 },
  { id: "s-fail", type: "error", content: "Reading **bridge-counter-march.xlsx**", filename: "bridge-counter-march.xlsx", reason: "The file is open in another program.", isComplete: true },
];

const REPLY: Message = {
  id: "steps-reply",
  role: "assistant",
  content: "Yes. On a rainy weekday the counters record about 22% fewer trips than on a dry weekday of the same month.",
  steps: STEPS,
  metrics: {
    model: "Preview",
    promptTokens: 0,
    responseTokens: 0,
    promptMs: 0,
    responseMs: 0,
    loadMs: 0,
    totalMs: 64_000,
    tokensPerSecond: 0,
    timeToFirstTokenMs: null,
    contextWindow: 0,
    gpuPercent: null,
  },
};

/** One finished turn with a thought, text, and a stretch of work with a failed step, to check how rows open. */
export function StepsPreview() {
  return (
    <div className="py-6 px-4 text-text-primary">
      <MessageItem
        msg={REPLY}
        idx={0}
        isGenerating={false}
        isLast
        onRegenerate={() => {}}
        onSwitchVersion={() => {}}
        copiedIndex={null}
        copyToClipboard={() => {}}
        settings={{ ...defaultSettings, showMetrics: false }}
        onEditMessage={() => {}}
      />
    </div>
  );
}
