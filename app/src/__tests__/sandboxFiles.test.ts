// @vitest-environment node
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
// @ts-expect-error plain script, no types
import { checkAndCopy, pinnedFiles, planCopies } from "../../scripts/sandbox-files.mjs";

const sha = (text: string) => createHash("sha256").update(text).digest("hex");
const made: string[] = [];
const temp = () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "sandbox-files-"));
  made.push(dir);
  return dir;
};
afterEach(() => made.splice(0).forEach((dir) => fs.rmSync(dir, { recursive: true, force: true })));

type Entry = { file: string; size: number; sha256: string };
type Build = Entry & { disk: Entry };
type Pins = {
  image: { tiers: Record<"minimal" | "standard" | "full", Record<"amd64" | "arm64", Build>> };
  krun: Record<"amd64" | "arm64" | "source", Entry>;
  vz: { release: string; arm64: Record<string, Entry> };
};

function pins(edit: (pin: Pins) => void = () => {}) {
  const entry = (file: string) => ({ file, size: file.length, sha256: sha(file) });
  const unpublished = { file: "", size: 0, sha256: "" };
  const later = { amd64: { ...unpublished, disk: unpublished }, arm64: { ...unpublished, disk: unpublished } };
  const pin: Pins = {
    image: {
      tiers: {
        minimal: {
          amd64: { ...entry("i-amd64.tar.zst"), disk: entry("i-amd64.ext4.zst") },
          arm64: { ...entry("i-arm64.tar.zst"), disk: entry("i-arm64.ext4.zst") },
        },
        standard: later,
        full: later,
      },
    },
    krun: { amd64: entry("k-amd64.tar.zst"), arm64: entry("k-arm64.tar.zst"), source: entry("k-src.tar.zst") },
    vz: { release: "sandbox-vz-1", arm64: { Image: entry("Image"), "initramfs.cpio.gz": entry("initramfs.cpio.gz") } },
  };
  edit(pin);
  const dir = temp();
  for (const [name, value] of Object.entries(pin)) fs.writeFileSync(path.join(dir, `sandbox-${name}-pin.json`), JSON.stringify(value));
  return dir;
}

function artifacts(skip = "") {
  const dir = temp();
  const groups: Record<string, string[]> = {
    "sandbox-image": ["i-amd64.tar.zst", "i-amd64.ext4.zst", "i-arm64.tar.zst", "i-arm64.ext4.zst", "SHA256SUMS.txt"],
    "sandbox-krun": ["k-amd64.tar.zst", "k-arm64.tar.zst", "k-src.tar.zst", "SHA256SUMS.txt"],
    "sandbox-vz": ["Image", "initramfs.cpio.gz", "SHA256SUMS.txt"],
  };
  for (const [group, files] of Object.entries(groups)) {
    fs.mkdirSync(path.join(dir, group));
    for (const file of files.filter((name) => name !== skip)) fs.writeFileSync(path.join(dir, group, file), file);
  }
  return dir;
}

describe("sandbox files in a build release", () => {
  it("names every file of the real pins, all three image tiers included, each with a size and a SHA-256", () => {
    const files = pinnedFiles(path.join(__dirname, "../../scripts"));
    expect(files).toHaveLength(17);
    expect(files.map((f: { file: string }) => f.file)).toContain("Image");
    for (const { size, sha256 } of files) {
      expect(size).toBeGreaterThan(0);
      expect(sha256).toMatch(/^[0-9a-f]{64}$/);
    }
  });

  it("copies exactly the pinned files when all of them match", () => {
    const out = temp();
    expect(checkAndCopy(pins(), artifacts(), out)).toEqual([]);
    expect(fs.readdirSync(out).sort()).toEqual(pinnedFiles(pins()).map((f: { file: string }) => f.file).sort());
  });

  it("refuses a missing file and copies nothing", () => {
    const out = path.join(temp(), "out");
    expect(checkAndCopy(pins(), artifacts("Image"), out)).toEqual(["Image found 0 times, not once"]);
    expect(fs.existsSync(out)).toBe(false);
  });

  it("refuses a file whose SHA-256 differs from its pin", () => {
    const changed = pins((pin) => (pin.krun.source.sha256 = sha("other")));
    expect(checkAndCopy(changed, artifacts())).toEqual([`k-src.tar.zst sha256 ${sha("k-src.tar.zst")} does not match pin ${sha("other")}`]);
  });

  it("refuses a pin still being bumped, with an empty SHA-256", () => {
    const bumping = pins((pin) => (pin.image.tiers.minimal.arm64.disk.sha256 = ""));
    expect(checkAndCopy(bumping, artifacts())).toEqual(["i-arm64.ext4.zst has no SHA-256 in its pin"]);
  });

  it("leaves out a tier that is not published yet and ships one once its files are pinned", () => {
    const files = (dir: string) => pinnedFiles(dir).map((f: { file: string }) => f.file);
    expect(files(pins())).not.toContain("");
    expect(files(pins())).toHaveLength(9);
    const published = pins((pin) => {
      pin.image.tiers.standard = {
        amd64: { file: "s-amd64.tar.zst", size: 15, sha256: sha("s-amd64.tar.zst"), disk: { file: "s-amd64.ext4.zst", size: 16, sha256: sha("s-amd64.ext4.zst") } },
        arm64: { file: "s-arm64.tar.zst", size: 15, sha256: sha("s-arm64.tar.zst"), disk: { file: "s-arm64.ext4.zst", size: 16, sha256: sha("s-arm64.ext4.zst") } },
      };
    });
    expect(files(published)).toHaveLength(13);
    expect(checkAndCopy(published, artifacts())).toEqual([
      "s-amd64.tar.zst found 0 times, not once",
      "s-amd64.ext4.zst found 0 times, not once",
      "s-arm64.tar.zst found 0 times, not once",
      "s-arm64.ext4.zst found 0 times, not once",
    ]);
  });

  it("refuses a pin that names a tier's file but has no SHA-256 for it", () => {
    const half = pins((pin) => (pin.image.tiers.full.amd64 = { ...pin.image.tiers.full.amd64, file: "f-amd64.tar.zst" }));
    expect(checkAndCopy(half, artifacts())).toContain("f-amd64.tar.zst has no SHA-256 in its pin");
  });

  it("refuses a file found twice, since either copy could be the one published", () => {
    const from = artifacts();
    fs.writeFileSync(path.join(from, "sandbox-image", "Image"), "Image");
    expect(checkAndCopy(pins(), from)).toEqual(["Image found 2 times, not once"]);
  });

  it("checks when run through a symlinked path", ({ skip }) => {
    const link = path.join(temp(), "sandbox-files.mjs");
    try {
      fs.symlinkSync(path.join(__dirname, "../../scripts/sandbox-files.mjs"), link);
    } catch (error) {
      // Windows refuses symlinks without Developer Mode or administrator rights.
      if ((error as NodeJS.ErrnoException).code === "EPERM") skip();
      throw error;
    }
    const run = spawnSync(process.execPath, [link, temp()], { encoding: "utf8" });
    expect(run.status).toBe(1);
    expect(run.stderr).toContain("found 0 times, not once");
  });

  it("refuses a file whose size differs from its pin", () => {
    const wrong = pins((pin) => (pin.vz.arm64.Image.size = 6));
    expect(checkAndCopy(wrong, artifacts())).toEqual(["Image is 5 bytes, not the pinned 6"]);
  });

  it("copies each pipeline the previous release holds and builds the rest", () => {
    const out = temp();
    expect(planCopies(pins(), artifacts("Image"), out)).toEqual({ image: "copy", krun: "copy", vz: "build" });
    expect(fs.readdirSync(path.join(out, "krun")).sort()).toEqual(["k-amd64.tar.zst", "k-arm64.tar.zst", "k-src.tar.zst"]);
    expect(fs.existsSync(path.join(out, "vz"))).toBe(false);
  });

  it("builds a pipeline whose pin changed since the previous release", () => {
    const changed = pins((pin) => (pin.krun.amd64.sha256 = sha("new")));
    expect(planCopies(changed, artifacts(), temp())).toEqual({ image: "copy", krun: "build", vz: "copy" });
  });

  it("builds everything when the previous release has no sandbox files", () => {
    expect(planCopies(pins(), temp(), temp())).toEqual({ image: "build", krun: "build", vz: "build" });
  });

  it("prints the plan as workflow outputs and the pinned names to download", () => {
    const script = path.join(__dirname, "../../scripts/sandbox-files.mjs");
    const plan = spawnSync(process.execPath, [script, "--plan", temp(), temp()], { encoding: "utf8" });
    expect(plan.stdout).toBe("image=build\nkrun=build\nvz=build\n");
    const names = spawnSync(process.execPath, [script, "--names"], { encoding: "utf8" });
    expect(names.stdout.trim().split("\n")).toEqual(pinnedFiles(path.join(__dirname, "../../scripts")).map((f: { file: string }) => f.file));
  });
});
