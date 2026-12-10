// Sets the app crate's version in src-tauri/Cargo.toml and src-tauri/Cargo.lock, so the user agent the binary sends
// names the release. The release jobs run it next to `npm version`. It edits text only and never touches the network.
//   node scripts/cargo-version.mjs <version>
import { readFileSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const CRATE = "draggy-win";
const VERSION = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;

/** Replaces the one match of `pattern`, whose first group is kept and whose quoted value becomes `version`. */
function replaceOnce(text, pattern, version, what) {
  if (!VERSION.test(version)) throw new Error(`not a version: ${version}`);
  const found = text.match(new RegExp(pattern.source, `${pattern.flags}g`)) ?? [];
  if (found.length !== 1) throw new Error(`expected one ${what}, found ${found.length}`);
  return text.replace(pattern, (_, head) => `${head}${version}"`);
}

/** The manifest with the version in its [package] table set, leaving dependency versions alone. */
export function setManifestVersion(toml, version) {
  return replaceOnce(toml, /^(\[package\]\r?\n(?:[^[\r\n].*\r?\n|\r?\n)*?version = ")[^"\r\n]*"/m, version, "[package] version");
}

/** The lockfile with the app crate's entry set to the version. */
export function setLockVersion(lock, version) {
  return replaceOnce(lock, new RegExp(`^(name = "${CRATE}"\\r?\\nversion = ")[^"\\r\\n]*"`, "m"), version, `${CRATE} lock entry`);
}

if (realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [version] = process.argv.slice(2);
  if (!version) throw new Error("usage: cargo-version.mjs <version>");
  const manifest = join(import.meta.dirname, "..", "src-tauri", "Cargo.toml");
  const lock = join(import.meta.dirname, "..", "src-tauri", "Cargo.lock");
  const nextManifest = setManifestVersion(readFileSync(manifest, "utf8"), version);
  const nextLock = setLockVersion(readFileSync(lock, "utf8"), version);
  writeFileSync(manifest, nextManifest);
  writeFileSync(lock, nextLock);
  console.log(`${CRATE} is ${version} in Cargo.toml and Cargo.lock`);
}
