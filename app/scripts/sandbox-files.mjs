import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, readFileSync, readdirSync, realpathSync, statSync } from "node:fs";
import { basename, join } from "node:path";
import { fileURLToPath } from "node:url";

const pin = (dir, name) => JSON.parse(readFileSync(join(dir, `sandbox-${name}-pin.json`), "utf8"));

// Minimal always ships; another tier ships once its files are named, so an unpublished tier is left out.
const imageFiles = (image) =>
  Object.entries(image.tiers)
    .flatMap(([tier, builds]) => ["amd64", "arm64"].flatMap((arch) => [builds[arch], builds[arch].disk]).map((entry) => ({ tier, ...entry })))
    .filter(({ tier, file }) => tier === "minimal" || file);

export function pinnedFiles(dir) {
  const image = pin(dir, "image");
  const krun = pin(dir, "krun");
  const vz = pin(dir, "vz");
  return [
    ...imageFiles(image).map((entry) => ({ ...entry, pipeline: "image" })),
    ...[krun.amd64, krun.arm64, krun.source].map((entry) => ({ ...entry, pipeline: "krun" })),
    ...Object.entries(vz.arm64).map(([file, { size, sha256 }]) => ({ file, size, sha256, pipeline: "vz" })),
  ].map(({ pipeline, file, size, sha256 }) => ({ pipeline, file, size, sha256 }));
}

export function checkAndCopy(pins, from, out, pipeline) {
  const found = new Map();
  for (const entry of readdirSync(from, { recursive: true, withFileTypes: true })) {
    if (entry.isFile()) found.set(entry.name, [...(found.get(entry.name) ?? []), join(entry.parentPath, entry.name)]);
  }
  const problems = [];
  const pinned = pinnedFiles(pins).filter((entry) => !pipeline || entry.pipeline === pipeline);
  const files = pinned.map(({ file, size, sha256 }) => {
    const paths = found.get(file) ?? [];
    const bytes = paths.length === 1 && statSync(paths[0]).size;
    if (!sha256) problems.push(`${file} has no SHA-256 in its pin`);
    else if (paths.length !== 1) problems.push(`${file} found ${paths.length} times, not once`);
    else if (bytes !== size) problems.push(`${file} is ${bytes} bytes, not the pinned ${size}`);
    else {
      const hash = createHash("sha256").update(readFileSync(paths[0])).digest("hex");
      if (hash !== sha256) problems.push(`${file} sha256 ${hash} does not match pin ${sha256}`);
    }
    return paths[0];
  });
  if (out && problems.length === 0) {
    mkdirSync(out, { recursive: true });
    for (const path of files) copyFileSync(path, join(out, basename(path)));
  }
  return problems;
}

// A pipeline is built only when the previous release lacks a file its pin names, as after a pin change.
export function planCopies(pins, previous, out) {
  const plan = (pipeline) => (checkAndCopy(pins, previous, join(out, pipeline), pipeline).length ? "build" : "copy");
  return { image: plan("image"), krun: plan("krun"), vz: plan("vz") };
}

if (realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [from, out] = process.argv.slice(2);
  if (!from) throw new Error("usage: sandbox-files.mjs <dir> [<out>] | --plan <previous> <out> | --names");
  if (from === "--names") {
    for (const { file } of pinnedFiles(import.meta.dirname)) console.log(file);
  } else if (from === "--plan") {
    const [previous, copied] = process.argv.slice(3);
    for (const [pipeline, step] of Object.entries(planCopies(import.meta.dirname, previous, copied))) console.log(`${pipeline}=${step}`);
  } else {
    const problems = checkAndCopy(import.meta.dirname, from, out);
    for (const problem of problems) console.error(`::error::${problem}`);
    if (problems.length) process.exit(1);
    console.log(`${pinnedFiles(import.meta.dirname).length} sandbox files match their pins`);
  }
}
