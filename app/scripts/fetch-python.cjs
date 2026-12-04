// Downloads the embeddable Python the chat workspace runs scripts with, into app/vendor/python.
// Plain standard library, about 10 MB. Run by hand or before the Tauri build.
const crypto = require("crypto");
const fs = require("fs");
const https = require("https");
const path = require("path");
const { execFileSync } = require("child_process");

const VERSION = "3.14.10";
const SHA256 = "90905e64a840557d8c1bc4f5b74db3d7ee85e3ffb217611cac1c7813acea4159";
const URL = `https://www.python.org/ftp/python/${VERSION}/python-${VERSION}-embed-amd64.zip`;
const target = path.join(__dirname, "..", "vendor", "python");

function download(url, file) {
  return new Promise((resolve, reject) => {
    https.get(url, (res) => {
      if (res.statusCode >= 300 && res.statusCode < 400 && res.headers.location) {
        res.resume();
        return download(res.headers.location, file).then(resolve, reject);
      }
      if (res.statusCode !== 200) return reject(new Error(`HTTP ${res.statusCode}`));
      res.pipe(fs.createWriteStream(file)).on("finish", resolve).on("error", reject);
    }).on("error", reject);
  });
}

/** The embeddable build ships a ._pth file that makes Python ignore the script's folder, so
 * `from helper import x` fails for a file next to the script. Without it Python starts normally;
 * the app sets PYTHONHOME to keep it on this folder's standard library. */
function dropPathFile() {
  for (const name of fs.readdirSync(target)) {
    if (name.endsWith("._pth")) fs.rmSync(path.join(target, name));
  }
}

async function main() {
  if (process.platform !== "win32") return;
  if (fs.existsSync(path.join(target, "python.exe"))) return dropPathFile();
  fs.mkdirSync(target, { recursive: true });
  const zip = path.join(target, "python.zip");
  await download(URL, zip);
  const hash = crypto.createHash("sha256").update(fs.readFileSync(zip)).digest("hex");
  if (hash !== SHA256) {
    fs.rmSync(target, { recursive: true, force: true });
    throw new Error(`Python archive hash mismatch: ${hash}`);
  }
  // Windows' own tar reads zip files; Expand-Archive failed under pwsh on the release runner.
  const tar = path.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe");
  execFileSync(tar, ["-xf", zip, "-C", target], { stdio: "inherit" });
  fs.rmSync(zip);
  if (!fs.existsSync(path.join(target, "python.exe"))) throw new Error("python.exe is missing after unpacking the archive");
  dropPathFile();
  console.log(`Python ${VERSION} ready in ${target}`);
}

main().catch((error) => {
  console.error(error.message);
  process.exit(1);
});
