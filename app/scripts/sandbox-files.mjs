// The sandbox files a build release carries: every file the three sandbox pins name, checked against its SHA-256.
//   sandbox-files.mjs <dir> [<out>]   finds each pinned file under <dir>, fails unless all match, copies them to <out>
import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, readFileSync, readdirSync } from "node:fs";
import { basename, join } from "node:path";
import { fileURLToPath } from "node:url";

const pin = (dir, name) => JSON.parse(readFileSync(join(dir, `sandbox-${name}-pin.json`), "utf8"));

/** Every file the image, libkrun and kernel pins name, as `{ file, sha256 }`. */
export function pinnedFiles(dir) {
  const image = pin(dir, "image");
  const krun = pin(dir, "krun");
  const vz = pin(dir, "vz");
  return [
    ...["amd64", "arm64"].flatMap((arch) => [image[arch], image[arch].disk]),
    krun.amd64,
    krun.arm64,
    krun.source,
    ...Object.entries(vz.arm64).map(([file, { sha256 }]) => ({ file, sha256 })),
  ].map(({ file, sha256 }) => ({ file, sha256 }));
}

/** Checks each pinned file found under `from`; returns one line per problem, and copies the files to `out` if none. */
export function collect(pins, from, out) {
  const found = new Map();
  for (const entry of readdirSync(from, { recursive: true, withFileTypes: true })) {
    if (entry.isFile()) found.set(entry.name, [...(found.get(entry.name) ?? []), join(entry.parentPath, entry.name)]);
  }
  const problems = [];
  const files = pinnedFiles(pins).map(({ file, sha256 }) => {
    const paths = found.get(file) ?? [];
    if (!sha256) problems.push(`${file} has no SHA-256 in its pin`);
    else if (paths.length !== 1) problems.push(`${file} found ${paths.length} times, not once`);
    else {
      const got = createHash("sha256").update(readFileSync(paths[0])).digest("hex");
      if (got !== sha256) problems.push(`${file} sha256 ${got} does not match pin ${sha256}`);
    }
    return paths[0];
  });
  if (out && problems.length === 0) {
    mkdirSync(out, { recursive: true });
    for (const path of files) copyFileSync(path, join(out, basename(path)));
  }
  return problems;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [from, out] = process.argv.slice(2);
  if (!from) throw new Error("usage: sandbox-files.mjs <dir> [<out>]");
  const problems = collect(import.meta.dirname, from, out);
  for (const problem of problems) console.error(`::error::${problem}`);
  if (problems.length) process.exit(1);
  console.log(`${pinnedFiles(import.meta.dirname).length} sandbox files match their pins`);
}
