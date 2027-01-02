// Looks for every setting the MCP catalogue asks for in the package that is meant to read it. Run it by hand before a
// release, from app/: node scripts/check-mcp-catalogue.mjs [id ...]
// It downloads each package's newest version into memory. Nothing is installed or run, and no key is needed.
import { readFileSync } from "node:fs";
import { gunzipSync } from "node:zlib";

const CATALOGUE = new URL("../../core/crates/mcp/data/catalogue.json", import.meta.url);
const REGISTRY = "https://registry.npmjs.org/";
const AT_ONCE = 8;

/** Text that may name a setting without the program reading it. */
const NOT_CODE = /\.(md|map|txt|ya?ml)$|\.d\.[cm]?ts$/i;

/** The files of a gzipped tar archive by path, without its top folder. */
function filesIn(archive) {
  const tar = gunzipSync(archive);
  const files = new Map();
  let longPath = "";
  for (let at = 0; at + 512 <= tar.length && tar[at] !== 0; ) {
    const field = (from, to) => tar.toString("utf8", at + from, at + to).split("\0")[0];
    const size = parseInt(field(124, 136).trim() || "0", 8);
    const kind = field(156, 157);
    const body = tar.subarray(at + 512, at + 512 + size);
    if (kind === "x") {
      longPath = /\d+ path=([^\n]*)\n/.exec(body.toString("utf8"))?.[1] ?? "";
    } else {
      const prefix = field(345, 500);
      const path = longPath || (prefix ? `${prefix}/${field(0, 100)}` : field(0, 100));
      longPath = "";
      if (kind === "0" || kind === "") files.set(path.replace(/^[^/]*\//, ""), body);
    }
    at += 512 + Math.ceil(size / 512) * 512;
  }
  return files;
}

async function get(url) {
  for (let attempt = 1; ; attempt += 1) {
    try {
      const answer = await fetch(url, { signal: AbortSignal.timeout(60_000) });
      if (answer.ok) return answer;
      throw new Error(`${answer.status} for ${url}`);
    } catch (error) {
      if (attempt === 3) throw error;
    }
  }
}

async function newest(name, range = "latest") {
  const manifest = await (await get(`${REGISTRY}${name.replaceAll("/", "%2f")}/${encodeURIComponent(range)}`)).json();
  return { manifest, files: filesIn(Buffer.from(await (await get(manifest.dist.tarball)).arrayBuffer())) };
}

/** Whether the code holds the word. A .NET program keeps its text as UTF-16. */
function holds(files, word) {
  const forms = [Buffer.from(word, "utf8"), Buffer.from(word, "utf16le")];
  return [...files].some(([path, body]) => !NOT_CODE.test(path) && forms.some((form) => body.includes(form)));
}

/** The words an entry relies on: the variables the server gets and the names of its fixed arguments. */
function wordsOf(entry) {
  const patterns = [...(entry.args ?? []), ...Object.values(entry.set ?? {})];
  const filledIn = (key) => patterns.some((pattern) => pattern.includes(`{${key}}`));
  return [
    ...(entry.env ?? []).map((variable) => variable.key).filter((key) => !filledIn(key)),
    ...Object.keys(entry.set ?? {}),
    ...(entry.args ?? []).map((arg) => arg.split("=")[0].replace(/^--/, "")),
  ];
}

/** The packages a server's own code may be split into: its maker's, and the program built for one system. */
function partsOf({ name, dependencies = {}, optionalDependencies = {} }) {
  const scope = name.startsWith("@") ? `${name.split("/")[0]}/` : null;
  const maker = scope ?? `@${name.split("-")[0]}`;
  const programs = Object.entries(optionalDependencies).filter(([part]) => /linux[-_](x64|amd64)$/.test(part));
  const own = Object.entries(dependencies).filter(([part]) => part.startsWith(maker) && part.includes("mcp"));
  return [...own, ...programs];
}

/** The file Draggy starts, as core/crates/mcp/src/provision.rs picks it. */
function startFile({ bin, main }) {
  const first = typeof bin === "string" ? bin : Object.values(bin ?? {})[0];
  return (first ?? main ?? "index.js").replace(/^\.\//, "");
}

async function check(entry) {
  const { manifest, files } = await newest(entry.package);
  const problems = [];
  if (!files.has(startFile(manifest))) problems.push(`starts ${startFile(manifest)}, which is not in the package`);

  let missing = wordsOf(entry).filter((word) => !holds(files, word));
  for (const [part, range] of partsOf(manifest)) {
    if (missing.length === 0) break;
    const { files: more } = await newest(part, /^\d[\w.-]*$/.test(range) ? range : "latest");
    missing = missing.filter((word) => !holds(more, word));
  }
  problems.push(...missing.map((word) => `never reads ${word}`));
  return { version: manifest.version, problems, deprecated: manifest.deprecated };
}

const asked = process.argv.slice(2);
const entries = JSON.parse(readFileSync(CATALOGUE, "utf8")).filter((entry) =>
  asked.length > 0 ? asked.includes(entry.id) : !entry.retired,
);
const remote = entries.filter((entry) => entry.transport === "http");
const waiting = entries.filter((entry) => entry.transport !== "http");
const total = waiting.length;
let failed = 0;

await Promise.all(
  Array.from({ length: AT_ONCE }, async () => {
    for (let entry = waiting.shift(); entry; entry = waiting.shift()) {
      const { version = "?", problems, deprecated } = await check(entry).catch((error) => ({
        problems: [`could not be checked: ${error.message}`],
      }));
      if (problems.length > 0) failed += 1;
      for (const problem of problems) console.log(`FAIL ${entry.id} (${entry.package} ${version}) ${problem}`);
      if (deprecated) console.log(`note ${entry.id} (${entry.package} ${version}) is deprecated: ${deprecated}`);
    }
  }),
);
for (const entry of remote) console.log(`note ${entry.id} is reached at ${entry.url} and was not checked`);
console.log(`${total - failed} of ${total} packages read every setting the catalogue asks for`);
process.exitCode = failed > 0 ? 1 : 0;
