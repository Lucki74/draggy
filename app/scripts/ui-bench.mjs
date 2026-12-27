/** Runs the built app in headless Chrome with a stand-in for the Rust side, replays replies at fixed speeds
 * and prints frame times, long tasks, React commits, memory and bytes sent over IPC.
 *
 *   npm run bench:ui -- [--out result.json] [--compare baseline.json] [--only open,stream] [--runs 3] [--app other/app] [--skip-build]
 *
 * With `--compare` and `--base-app other/app`, a regression only counts when it comes back after both apps were measured again. */
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { chromium } from "playwright";
import { regressions, repeated } from "./ui-bench/compare.mjs";
import { installFakeShell } from "./ui-bench/shell.mjs";
import { attachmentChat, latestChat, longChat, smallChats, streamedReply } from "./ui-bench/seed.mjs";

const args = process.argv.slice(2);
const option = (name) => {
  const at = args.indexOf(`--${name}`);
  return at < 0 ? undefined : args[at + 1];
};
const only = option("only")?.split(",");
const wants = (name) => !only || only.includes(name);

const STREAM_SPEEDS = option("speeds")?.split(",").map(Number) ?? [50, 200, 1000];
const CHARS_PER_TOKEN = 4;
const STREAM_SECONDS = 12;
/** A page that cannot keep up is reported as it stands instead of holding up the run. */
const STREAM_LIMIT_MS = 40_000;
const RUNS = Math.max(1, Number(option("runs") ?? (option("profile") || option("trace") || option("shot") ? 1 : 3)));
if (!Number.isInteger(RUNS)) throw new Error(`Invalid --runs value: ${option("runs")}`);

const appDir = path.resolve(option("app") ?? ".");
/** Each app keeps its own build, so two can be measured in turn without building again. */
const buildDir = path.join(tmpdir(), "draggy-ui-bench", createHash("sha256").update(appDir).digest("hex").slice(0, 12));
if (!args.includes("--skip-build") || !existsSync(path.join(buildDir, "index.html"))) {
  const vite = path.join(appDir, "node_modules/vite/bin/vite.js");
  const built = spawnSync(process.execPath, [vite, "build", "--outDir", buildDir, "--emptyOutDir", "--logLevel", "error"], { cwd: appDir, stdio: "inherit" });
  if (built.status !== 0) process.exit(built.status ?? 1);
}

const MIME = { ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".wasm": "application/wasm", ".woff2": "font/woff2", ".json": "application/json" };

let speed = 200;

function streamReply(response) {
  const tokensPerSecond = speed;
  const text = streamedReply(tokensPerSecond * CHARS_PER_TOKEN * STREAM_SECONDS);
  response.writeHead(200, { "Content-Type": "text/event-stream" });
  const startedAt = performance.now();
  let sent = 0;
  const timer = setInterval(() => {
    const due = Math.min(text.length, Math.floor(((performance.now() - startedAt) / 1000) * tokensPerSecond) * CHARS_PER_TOKEN);
    let events = "";
    for (; sent < due; sent += CHARS_PER_TOKEN) {
      events += `data: ${JSON.stringify({ choices: [{ index: 0, delta: { content: text.slice(sent, sent + CHARS_PER_TOKEN) } }] })}\n\n`;
    }
    if (events) response.write(events);
    if (sent < text.length) return;
    clearInterval(timer);
    response.end(`data: ${JSON.stringify({ choices: [{ index: 0, delta: {}, finish_reason: "stop" }] })}\n\ndata: [DONE]\n\n`);
  }, 5);
  response.on("close", () => clearInterval(timer));
}

/** An older app, such as the base branch in CI, cannot ask for one chat and gets them all whole. */
const scriptsDir = path.join(buildDir, "assets");
const readsOneChat = readdirSync(scriptsDir).some((file) => file.endsWith(".js") && /db:load-chat["'`]/.test(readFileSync(path.join(scriptsDir, file), "utf8")));

/** Kept out of the page, where they would count as the app's own memory. */
let storedChats = [];

/** What `load_chat_preview` leaves out in core/crates/storage/src/chats.rs. */
const PREVIEW_ATTACHMENT_BYTES = 256 * 1024;

/** The app keeps attachments apart from the messages, so a preview never reads the large ones. Written ahead here for the same reason. */
let storedPreviews = new Map();

function previewOf(whole) {
  let attachmentsLeftOut = false;
  const withoutLarge = (key, value) => {
    if (key !== "content" || typeof value !== "string" || !value.startsWith("data:") || value.length <= PREVIEW_ATTACHMENT_BYTES) return value;
    attachmentsLeftOut = true;
    return "";
  };
  const chat = JSON.stringify(whole, withoutLarge);
  return `{"chat":${chat},"attachmentsLeftOut":${attachmentsLeftOut}}`;
}

function answerChat(id, preview) {
  if (preview && storedPreviews.has(id)) return storedPreviews.get(id);
  return JSON.stringify({ chat: storedChats.find((chat) => chat.id === id) ?? null, attachmentsLeftOut: false });
}

function answerStored(id, preview) {
  if (id) return answerChat(id, preview);
  return JSON.stringify(readsOneChat ? storedChats.map((chat) => ({ ...chat, messages: null, messageCount: chat.messages.length })) : storedChats);
}

const server = createServer((request, response) => {
  const { pathname: encodedPath, searchParams } = new URL(request.url, "http://localhost");
  const pathname = decodeURIComponent(encodedPath);
  if (pathname === "/__gateway/chat") {
    request.resume();
    request.on("end", () => streamReply(response));
    return;
  }
  if (pathname.startsWith("/__bench/chats")) {
    response.writeHead(200, { "Content-Type": "application/json" });
    response.end(answerStored(pathname.split("/")[3], searchParams.has("preview")));
    return;
  }
  const file = path.join(buildDir, pathname === "/" ? "index.html" : pathname);
  if (!file.startsWith(buildDir) || !existsSync(file)) {
    response.writeHead(404).end();
    return;
  }
  response.writeHead(200, { "Content-Type": MIME[path.extname(file)] ?? "application/octet-stream" });
  response.end(readFileSync(file));
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const origin = `http://127.0.0.1:${server.address().port}`;

const browser = await chromium.launch({ channel: process.env.UI_BENCH_CHANNEL ?? "chrome", headless: true });

async function openApp(chats) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const page = await context.newPage();
  page.on("pageerror", (error) => console.error("page error:", error.stack));
  page.on("console", (entry) => args.includes("--verbose") && console.error(entry.text()));
  storedChats = chats;
  storedPreviews = new Map(chats.map((chat) => [chat.id, previewOf(chat)]));
  await page.addInitScript(installFakeShell);
  await page.goto(origin);
  await page.waitForSelector("[data-region=composer] form textarea", { timeout: 10_000 });
  await page.waitForTimeout(1500);
  const cdp = await context.newCDPSession(page);
  await cdp.send("Performance.enable");
  return { page, cdp, close: () => context.close() };
}

async function counters(cdp) {
  const { metrics } = await cdp.send("Performance.getMetrics");
  return Object.fromEntries(metrics.map(({ name, value }) => [name, value]));
}

async function heapMb(cdp) {
  await cdp.send("HeapProfiler.collectGarbage");
  return (await counters(cdp)).JSHeapUsedSize / 1024 / 1024;
}

const round = (value) => Math.round(value * 10) / 10;
const median = (values) => {
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[mid] : round((sorted[mid - 1] + sorted[mid]) / 2);
};

/** The key presses of a run tend to be fast or slow together, and a median would jump between the two kinds of run. */
const average = (values) => round(values.reduce((sum, value) => sum + value, 0) / values.length);
const combine = (name, values) => (name === "slowPressPercent" ? average(values) : median(values));

async function openChat(page, title) {
  await page.evaluate(() => window.__bench.reset());
  const opened = await page.evaluate(async (wanted) => {
    const row = [...document.querySelectorAll("button, a, [role=button]")].find((element) => element.textContent?.trim().startsWith(wanted));
    if (!row) throw new Error(`No sidebar row titled ${wanted}`);
    const shownTable = () => document.querySelector("[data-region=transcript] table");
    const previous = shownTable();
    const startedAt = performance.now();
    row.click();
    while (!shownTable() || shownTable() === previous) await new Promise(requestAnimationFrame);
    await new Promise((resolve) => requestAnimationFrame(() => setTimeout(resolve)));
    return performance.now() - startedAt;
  }, title);
  await page.waitForTimeout(1500);
  return { openMs: round(opened), longestTaskMs: round((await page.evaluate(() => window.__bench.read())).longestTask) };
}

async function scrollChat(page) {
  await page.evaluate(() => window.__bench.reset());
  await page.mouse.move(640, 300);
  for (let step = 0; step < 60; step += 1) {
    await page.mouse.wheel(0, step < 30 ? -900 : 900);
    await page.waitForTimeout(16);
  }
  const read = await page.evaluate(() => window.__bench.read());
  return { frameP95Ms: round(read.frameP95), longestTaskMs: round(read.longestTask) };
}

async function streamAt(page, cdp, tokensPerSecond) {
  if (option("profile")) {
    await cdp.send("Profiler.enable");
    await cdp.send("Profiler.start");
  }
  if (option("trace")) await browser.startTracing(page, { path: option("trace") });
  speed = tokensPerSecond;
  const composer = page.locator("[data-region=composer] form textarea");
  await composer.fill("Compare the two storage designs and show the code.");
  await composer.press("Enter");
  await page.waitForFunction(() => window.__bench.streaming(), undefined, { timeout: 8_000 });
  await page.evaluate(() => window.__bench.reset());
  const before = await counters(cdp);
  const startedAt = Date.now();
  let presses = 0;
  while (await page.evaluate(() => window.__bench.streaming())) {
    if (Date.now() - startedAt > STREAM_LIMIT_MS) break;
    await composer.press("a");
    presses += 1;
    await page.waitForTimeout(250);
  }
  await page.waitForTimeout(700);
  if (option("shot")) await page.screenshot({ path: option("shot") });
  const seconds = (Date.now() - startedAt) / 1000;
  const after = await counters(cdp);
  const read = await page.evaluate(() => window.__bench.read());
  if (option("trace")) await browser.stopTracing();
  if (option("profile")) writeFileSync(option("profile"), JSON.stringify((await cdp.send("Profiler.stop")).profile));
  await composer.fill("");
  return {
    frameP95Ms: round(read.frameP95),
    longestTaskMs: round(read.longestTask),
    longTaskTotalMs: round(read.longTaskTotal),
    slowPressPercent: round((read.slowPresses / presses) * 100),
    seconds: round(seconds),
    commits: read.commits,
    cpuPercent: round(((after.TaskDuration - before.TaskDuration) / seconds) * 100),
    ipcMb: round(read.ipcBytes / 1024 / 1024),
  };
}

async function idleAt(page, cdp) {
  await page.evaluate(() => window.__bench.reset(false));
  const before = await counters(cdp);
  await page.waitForTimeout(4000);
  const after = await counters(cdp);
  return { idleCpuPercent: round(((after.TaskDuration - before.TaskDuration) / 4) * 100) };
}

const results = {};

const scenarios = [
  async (out) => {
    if (!wants("memory")) return;
    const { page, cdp, close } = await openApp(smallChats(200));
    out["200 chats"] = { heapMb: round(await heapMb(cdp)), ...(await idleAt(page, cdp)) };
    await close();
  },
  async (out) => {
    if (!wants("attachments")) return;
    const { page, cdp, close } = await openApp([latestChat(), attachmentChat()]);
    out["20 MB of attachments"] = { ...(await openChat(page, "Attachment chat")), heapMb: round(await heapMb(cdp)) };
    await close();
  },
  async (out) => {
    if (!wants("open")) return;
    const { page, cdp, close } = await openApp([latestChat(), longChat()]);
    out["500 messages"] = { ...(await openChat(page, "Long chat")), heapMb: round(await heapMb(cdp)) };
    out["500 messages, scrolling"] = await scrollChat(page);
    await close();
  },
  ...STREAM_SPEEDS.map((tokensPerSecond) => async (out) => {
    if (!wants("stream")) return;
    const { page, cdp, close } = await openApp([latestChat(), longChat()]);
    await openChat(page, "Long chat");
    out[`${tokensPerSecond} tokens/s`] = await streamAt(page, cdp, tokensPerSecond);
    await close();
  }),
];

/** One at a time: scenarios that share the machine would measure each other. */
let failed = false;
try {
  for (const run of scenarios) {
    const samples = [];
    for (let index = 0; index < RUNS; index += 1) {
      const sample = {};
      await run(sample);
      if (Object.keys(sample).length) samples.push(sample);
    }
    if (!samples.length) continue;
    for (const scenario of Object.keys(samples[0])) {
      results[scenario] = Object.fromEntries(
        Object.keys(samples[0][scenario]).map((name) => [name, combine(name, samples.map((sample) => sample[scenario][name]))]),
      );
    }
  }
} catch (error) {
  console.error(error);
  failed = true;
} finally {
  await browser.close();
  server.close();
}

for (const [scenario, values] of Object.entries(results)) {
  console.log(`${scenario.padEnd(26)}${Object.entries(values).map(([name, value]) => `${name} ${value}`).join("  ")}`);
}
if (option("out")) writeFileSync(option("out"), `${JSON.stringify(results, null, 2)}\n`);

/** Measures a built app once more, in a process of its own like the first time. */
function measureAgain(app) {
  console.log(`Measuring ${app} again`);
  const out = path.join(tmpdir(), "draggy-ui-bench", "again.json");
  const same = ["speeds", "only", "runs"].flatMap((name) => (option(name) ? [`--${name}`, option(name)] : []));
  const run = spawnSync(process.execPath, [process.argv[1], "--app", app, "--skip-build", ...same, "--out", out], { stdio: "inherit" });
  if (run.status !== 0) throw new Error(`Could not measure ${app} again`);
  return JSON.parse(readFileSync(out, "utf8"));
}

const describeRegression = ({ scenario, name, before, after }) => `${scenario}: ${name} went from ${before} to ${after}`;

if (option("compare")) {
  let found = regressions(JSON.parse(readFileSync(option("compare"), "utf8")), results);
  if (found.length && option("base-app") && !failed) {
    for (const one of found) console.log(`Slower in ${describeRegression(one)}`);
    console.log("Only a slowdown that comes back counts, so both apps are measured again.");
    const second = regressions(measureAgain(path.resolve(option("base-app"))), measureAgain(appDir));
    for (const one of second) console.log(`Slower the second time in ${describeRegression(one)}`);
    found = repeated(found, second);
    if (!found.length) console.log("No slowdown came back.");
  }
  for (const one of found) console.error(`Regression in ${describeRegression(one)}`);
  if (found.length) failed = true;
}
process.exit(failed ? 1 : 0);
