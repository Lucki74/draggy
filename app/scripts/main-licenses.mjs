/** Writes the licenses of the production dependencies the main process ships. The renderer's own
 * bundle is covered by the license plugin in vite.config.ts. */
import { writeFile, mkdir } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { init } from "license-checker-rseidelsohn";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const OUT = path.join(ROOT, "dist", "THIRD-PARTY-LICENSES-main.txt");

const found = await new Promise((resolve, reject) => {
  init({ start: ROOT, production: true, excludePrivatePackages: true }, (err, json) => (err ? reject(err) : resolve(json)));
});

const own = new RegExp(`^draggy@`);
const npmBlocks = Object.entries(found)
  .filter(([name]) => !own.test(name))
  .sort(([a], [b]) => a.localeCompare(b))
  .map(([name, info]) => {
    const lines = [name, `License: ${info.licenses}`];
    if (info.repository) lines.push(`Source: ${info.repository}`);
    if (info.publisher) lines.push(`Publisher: ${info.publisher}`);
    return lines.join("\n");
  });

// Bundled binaries that npm does not describe, listed by hand. The build runs on the system it packages.
const ffmpeg =
  process.platform === "darwin"
    ? { license: "LGPL-3.0-or-later", url: "https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz", build: "9.1, built by scripts/build-ffmpeg-mac.sh" }
    : { license: "LGPL-3.0-or-later", url: "https://github.com/BtbN/FFmpeg-Builds", build: "n9.1-7-gb19b76de55, BtbN lgpl build" };
const handListed = [
  {
    name: "FFmpeg",
    license: ffmpeg.license,
    url: ffmpeg.url,
    note: `Ships as the ffmpeg and ffprobe sidecars (${ffmpeg.build}); FFmpeg source at https://github.com/FFmpeg/FFmpeg`,
  },
  {
    name: "dav1d",
    license: "BSD-2-Clause",
    url: "https://code.videolan.org/videolan/dav1d",
    note: "Linked into the ffmpeg and ffprobe sidecars on every system to decode AV1",
  },
  {
    name: "gst-libav",
    license: "LGPL-2.1-or-later",
    url: "https://gstreamer.freedesktop.org/src/gst-libav/",
    note: "The Linux AppImage ships 1.24.13 with the decoders of FFmpeg 7.1.6, built by scripts/build-gst-libav-linux.sh",
  },
  {
    name: "Python",
    license: "PSF-2.0",
    url: "https://www.python.org/downloads/source/",
    note: "The embeddable Python 3.14 ships in the Windows installer's python folder",
  },
];
const extraBlocks = handListed.map(({ name, license, url, note }) =>
  [name, `License: ${license}`, `Source: ${url}`, `Note: ${note}`].join("\n"),
);
const blocks = [...npmBlocks, ...extraBlocks];

await mkdir(path.dirname(OUT), { recursive: true });
await writeFile(OUT, `Production dependencies of the Draggy main process\n\n${blocks.join("\n\n")}\n`);
console.log(`${blocks.length} packages written to ${path.relative(ROOT, OUT)}`);
