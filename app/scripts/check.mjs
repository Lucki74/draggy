// Runs the typecheck, the linter and the tests at the same time, and prints each one's output whole, in that order.
// On a machine short of memory, --serial or DRAGGY_SERIAL_CHECK=1 runs them one after another.
//   node scripts/check.mjs [--serial]
import { spawn } from "node:child_process";
import { join } from "node:path";

const STEPS = ["typecheck", "lint", "test"];
const appDir = join(import.meta.dirname, "..");
const serial = process.argv.includes("--serial") || process.env.DRAGGY_SERIAL_CHECK === "1";

/** Starts one npm script. npm's own CLI runs through node, since Windows cannot spawn npm.cmd without a shell. */
function startNpm(step) {
  const env = { ...process.env };
  if (process.stdout.isTTY && !("NO_COLOR" in env)) env.FORCE_COLOR ??= "1";
  const options = { cwd: appDir, env, stdio: ["ignore", "pipe", "pipe"] };
  const npmCli = process.env.npm_execpath;
  if (npmCli) return spawn(process.execPath, [npmCli, "run", "--silent", step], options);
  return spawn(`npm run --silent ${step}`, { ...options, shell: true });
}

function runStep(step) {
  return new Promise((resolve, reject) => {
    const started = performance.now();
    const chunks = [];
    const child = startNpm(step);
    child.stdout.on("data", (chunk) => chunks.push(chunk));
    child.stderr.on("data", (chunk) => chunks.push(chunk));
    child.on("error", reject);
    child.on("close", (code) => {
      const seconds = ((performance.now() - started) / 1000).toFixed(1);
      resolve({ step, passed: code === 0, seconds, output: Buffer.concat(chunks).toString().trimEnd() });
    });
  });
}

/** The header of a failed step starts with FAIL, which scripts/filter-test-output.sh keeps with the lines after it. */
function report({ step, passed, seconds, output }) {
  console.log(`${passed ? "PASS" : "FAIL"} ${step} (${seconds}s)`);
  if (output) console.log(output);
  console.log();
}

console.log(`Running ${STEPS.join(", ")} ${serial ? "one after another" : "in parallel"}\n`);
const running = serial ? [] : STEPS.map(runStep);
const failed = [];
for (const [i, step] of STEPS.entries()) {
  const result = await (running[i] ?? runStep(step));
  report(result);
  if (!result.passed) failed.push(step);
}
console.log(failed.length ? `Check failed: ${failed.join(", ")}` : "Check passed");
process.exitCode = failed.length ? 1 : 0;
