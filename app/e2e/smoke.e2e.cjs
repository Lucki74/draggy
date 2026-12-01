// Smoke specs against a debug build over CDP. Run with npm run e2e; set DRAGGY_EXE to pick the build.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { after, before, test } = require("node:test");
const { launch, inPage, waitFor, sleep, hideStarNotice, openWorkspace, submitText } = require("../scripts/tauri-app.cjs");
const mock = require("./mockProvider.cjs");

let app;
let provider;
let project;
let dialogTarget;

const bodyText = (page) => inPage(page, () => document.body.innerText);

before(async () => {
  provider = await mock.start();
  const work = fs.mkdtempSync(path.join(require("node:os").tmpdir(), "draggy-e2e-work-"));
  project = path.join(work, "project");
  dialogTarget = path.join(work, "picked");
  fs.mkdirSync(project);
  fs.mkdirSync(dialogTarget);
  app = await launch({ port: Number(process.env.DRAGGY_E2E_PORT || 9222), prefix: "draggy-e2e-", env: { DRAGGY_E2E_DIALOG: dialogTarget } });
});

after(async () => {
  await app?.close();
  provider?.server.close();
  if (project) fs.rmSync(path.dirname(project), { recursive: true, force: true });
});

test("boots to a usable window", async () => {
  await waitFor(() => inPage(app.page, () => document.readyState === "complete" && document.body.innerText.trim().length > 0), { label: "the first paint" });
  const errors = await inPage(app.page, () => document.querySelectorAll("[data-error-boundary]").length);
  assert.equal(errors, 0);
});

test("sends a message and streams the reply", async () => {
  const ref = await inPage(app.page, async (data) => {
    await window.draggy.onboarding.complete("provider");
    const added = await window.draggy.providers.add({ type: "custom", label: "E2E", baseUrl: data.baseUrl });
    const id = added.instance.id;
    await window.draggy.providers.update(id, { enabled: true, pinnedModels: ["e2e-model"], modelOverrides: { "e2e-model": { tools: true } } });
    await window.draggy.workspaces.save({ id: "e2e", name: "e2e", kind: "project", rootPath: data.project, permissionMode: "acceptEdits", settings: {} });
    const saved = JSON.parse(localStorage.getItem("draggy_settings") || "{}");
    localStorage.setItem("draggy_settings", JSON.stringify({ ...saved, modelName: `@${id}/e2e-model`, language: "en" }));
    const clean = new URL(location.href);
    clean.search = "";
    history.replaceState(null, "", clean.toString());
    return `@${id}/e2e-model`;
  }, { baseUrl: provider.baseUrl, project });
  assert.match(ref, /^@.+\/e2e-model$/);
  await app.page.reload();
  await waitFor(() => inPage(app.page, () => Boolean(document.querySelector("[data-region=composer] form textarea"))), { label: "the composer" });
  await hideStarNotice(app.page);
  await submitText(app.page, "Say hello");
  await waitFor(async () => (await bodyText(app.page)).includes(mock.REPLY), { timeout: 60_000, label: "the streamed reply" });
});

test("edits a file then Undo restores it", async () => {
  await openWorkspace(app.page, "e2e", "code");
  await submitText(app.page, "Please make the file now");
  const written = path.join(project, mock.FILE);
  await waitFor(() => fs.existsSync(written), { timeout: 60_000, label: "the file the agent wrote" });
  const clicked = await waitFor(
    () => inPage(app.page, () => {
      // The finished turn folds its file card; open it so the step's Undo shows.
      const buttons = [...document.querySelectorAll("button")];
      const card = buttons.find((button) => /^(Created|Edited) \d+ file/.test(button.textContent.trim()) && button.getAttribute("aria-expanded") !== "true");
      card?.click();
      const undo = [...document.querySelectorAll("button")].find((button) => /^undo/i.test((button.textContent || button.getAttribute("aria-label") || "").trim()));
      undo?.click();
      return Boolean(undo);
    }),
    { timeout: 30_000, label: "the Undo button" },
  );
  assert.ok(clicked);
  await waitFor(() => !fs.existsSync(written), { timeout: 15_000, label: "the file to be removed" });
});

test("opens a folder through the dialog hook", async () => {
  const picked = await inPage(app.page, () => window.draggy.workspaces.pickFolder());
  assert.equal(picked.success, true);
  assert.equal(path.resolve(picked.path), path.resolve(dialogTarget));
});

test("exports a chat through the dialog hook", async () => {
  const result = await inPage(app.page, () => window.draggy.exportChat({ defaultName: "e2e", content: "# e2e export\n", ext: "md" }));
  assert.equal(result.saved, true);
  await sleep(200);
  assert.equal(fs.readFileSync(`${dialogTarget}.md`, "utf8"), "# e2e export\n");
});
