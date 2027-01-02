# Releasing Draggy

Draggy updates itself from GitHub Releases. A build is one run of the Release workflow: it builds the Tauri app for Windows, macOS and Linux, then publishes a release with the installers, the signed Tauri updater feeds, the `draggy-acp` archives, the sandbox files and `SHA256SUMS.txt`.

## Cutting a build

Builds are numbered. The Release workflow takes the next number N from the highest `b-N` tag and
builds the app as version `3.0.N`. The release is named `build-N`, the tag is `b-N`, and the app
shows it as "build N". Version `3.0.0` in `package.json` is the development build and is never
released.

1. Check that `main` is green on Windows, macOS and Linux.
2. From `app/`, run `node scripts/check-mcp-catalogue.mjs`. It needs the network and looks for each setting the MCP
   catalogue asks for in the newest package. Correct an entry it reports before you release.
3. Write the notes (see below).
4. From the Actions tab, run Release on `main` with the notes, or from a terminal:

```bash
gh workflow run release.yml --ref main -f notes="$(cat notes.md)"
```

A stable build runs only from `main` and only by hand (see The dev channel for the automatic one). The publish job waits for the
Windows, macOS and Linux builds and for CI on the same commit, and for Core when it ran, so a failure in any of them
means nothing is published. A failed CI or Core run first gets its failed jobs run once more. The builds do not repeat those tests.

The release is created as a draft, the files are uploaded, and only then is it published and marked
Latest. A failed upload therefore never leaves a half-empty release that installed apps would pick up.
The publish job checks that every installer and feed is there, and that every sandbox file matches its pin, before it creates the release. `SHA256SUMS.txt` lists every file in the release.

### Notes

Notes are Markdown with an `**Updates**` heading and a `**Fixes**` heading, each followed by a
bulleted list (`* `), one short line per change. Say what changed for the user, with no dashes in
the text. Leave out a heading with nothing under it, and refactors nobody would notice. The
workflow appends the `**Full Changelog**` line. The notes become the release body.
While a build is in preparation, the notes file is `.github/RELEASE-NOTES-BUILD-X.md`. Rename
it to `.github/RELEASE-NOTES-BUILD-<n>.md` once the build number is known, and keep only one such file.

### Dry run

```bash
gh workflow run release.yml --ref main -f dry_run=true -f notes="dry run"
```

A dry run builds all three systems, takes the sandbox files as a release does and checks them against their pins, skips
the publish job, and keeps everything as workflow artifacts (`dist-sandbox` holds the sandbox files). It creates no tag and no release, so it
does not use up a build number. It can run on a branch CI has not tested, so the Windows job also runs `npm run check` and
the macOS and Linux jobs run the Rust tests in `app/src-tauri`.

## The Windows build

The Windows job runs on `windows-latest` in `app/`. It:

1. Fetches the pinned `node.exe` into `vendor/node/` and checks its SHA-256 against `scripts/node-pin.json`.
2. Runs `npm run stage:sidecars`, which copies that `node.exe` into `src-tauri/binaries/`.
3. On a dry run, runs `npm run check`.
4. Runs `npm run tauri:build`, which builds the NSIS installer with `src-tauri/tauri.release.conf.json`. That file adds the bundled Python from `vendor/python/` and turns on `createUpdaterArtifacts`, so the build also writes a `.sig` next to the setup.
5. Renames the setup to `draggy_3.0.N_setup.exe` and writes the Tauri updater feed, `latest-windows.json`.

Build inputs are the Rust crate in `src-tauri/`, the React app in `src/`, and the `node.exe` sidecar. The installer is per-user (`installMode: currentUser`).

## The macOS build

Two `macos-build` jobs run side by side on `macos-15` in `app/`, one for Apple silicon and one for Intel, and the `macos` job then joins their apps into one. In each build, `scripts/fetch-sidecars-unix.sh mac` fetches `node` for both Intel and Apple silicon and checks it against `scripts/node-pin-macos.json`. `scripts/build-ffmpeg-mac.sh` builds `ffmpeg` and `ffprobe` for both from the source pinned in `scripts/ffmpeg-pin-macos.json`; the job caches the result under the hash of the pin and the script, right after building it. GitHub drops that cache after 7 days without a read, so a change to either file or a week without a release pays the build again (a few minutes). The job then runs `npx tauri build --target <its architecture>` with `tauri.release.conf.json` and `tauri.release.unix.conf.json` (the second drops the Windows-only resources). The `macos` job takes the arm64 app and joins every program in `Contents/MacOS` and `Contents/Resources/node/node` with its Intel copy through `lipo`, so one app runs on both kinds of Mac. It fails when any other program in the app holds a single architecture, apart from the sandbox launcher. Only this job gets the update key, and it runs no dependency's build or install script. The app needs macOS 14 or newer. Before the Tauri build the job builds the command sandbox launcher in `app/sandbox`, for arm64 only like its guest, and `tauri.macos.conf.json` puts it in the bundle at `Contents/Resources/sandbox/draggy-sandbox`.

The app is signed ad hoc (`codesign --force --deep --sign -`) and not notarized, which is why the first open needs the Gatekeeper step. The launcher is then signed again with `app/sandbox/vz.entitlements`, since the Virtualization framework needs `com.apple.security.virtualization`, and the app is sealed again; the job fails if the bundled launcher lacks that entitlement. Signing changes the bundle, so the job packs the signed app again as `.app.tar.gz` and signs that with `tauri signer sign`. The download is `Draggy-3.0.N-macos-universal.zip`; the updater gets the `.app.tar.gz` and its `.sig`.

## The Linux build

The Linux job runs on `ubuntu-24.04` in `app/`. `scripts/fetch-sidecars-unix.sh linux` fetches `node`, `ffmpeg` and `ffprobe` and checks them against `scripts/node-pin-linux.json` and `scripts/ffmpeg-pin-linux.json`. `scripts/stage-sidecars-linux.sh` stages them, and `npx tauri build` with the same two release configs builds the `.deb`, `.rpm` and AppImage, each with a `.sig` for the updater. The job renames them to `draggy_3.0.N_amd64.deb`, `draggy-3.0.N-1.x86_64.rpm` and `draggy_3.0.N_amd64.AppImage`, the names draggy.org looks for.

## The command line tool

Each job builds `draggy` from `core/crates/acp` with `DRAGGY_BUILD` set to N, so `draggy --version` prints `draggy build N`, and runs that check on what it packaged. The staging scripts copy it from `core/target`; a build that is not a release gets an empty stand-in when it is missing.

- The Windows installer does not ship it. Earlier builds put it in `bin\draggy.exe`, added that folder to the user's `Path` and saved the installer's choice as `InstallCli` under `HKCU\Software\The Draggy authors\Draggy`. When an install or the uninstaller finds `bin` or `InstallCli`, it deletes `bin\draggy.exe`, the empty `bin` folder and `InstallCli`, and takes the folder off the `Path`. Windows PowerShell rewrites the `Path` unexpanded and in its own type, since NSIS strings stop at 1024 characters. The job checks that a fresh install leaves a `REG_EXPAND_SZ` `Path` longer than 1024 characters as it was, then puts back what an earlier build left and checks that an update and an uninstall each take it all off without changing the rest of that `Path`.
- macOS ships one universal binary at `Contents/MacOS/draggy`, and Linux puts it at `/usr/bin/draggy` in the `.deb`, `.rpm` and AppImage. On macOS and in the AppImage, Settings, General links it into a folder on `PATH`. The job also starts the AppImage's copy the way that link does.

Each job also packs the tool alone into an archive for ACP clients, which unpack it and start `draggy` from the archive root:

| Archive | Holds |
|---|---|
| `draggy-acp-darwin-aarch64.tar.gz` | `draggy`, arm64 only |
| `draggy-acp-linux-x86_64.tar.gz` | `draggy`, x86_64 |
| `draggy-acp-windows-x86_64.zip` | `draggy.exe`, x86_64 |

The names carry no build number, so `releases/latest/download/<archive>` always gives the newest stable build. On Windows `draggy.exe` links the Visual C++ runtime statically (`+crt-static`) and the job fails if `vcruntime140` still appears in the binary. The macOS job copies `draggy` out of the arm64 app, clears its extended attributes and signs the copy ad hoc without entitlements. Before packing it checks the signature, that the binary is arm64 only, and that `otool -L` lists only libraries under `/usr/lib/` or `/System/Library/`. It packs with `COPYFILE_DISABLE=1`, so the archive has no `._draggy` entry. Every job then checks that the archive holds only the tool, unpacks it into an empty folder and runs `--version` there. On macOS it also checks the signature and that the unpacked file has no `com.apple.quarantine` attribute. The publish job refuses to publish when any of the three is missing. `SHA256SUMS.txt` lists them on `b-N` and on `build-latest-dev`.

The ffmpeg builds for Windows and Linux are BtbN's `lgpl` builds (LGPL, no x264 or x265), pinned to a month-end `autobuild-*` release, which BtbN keeps for two years, and to the SHA-256 of each archive or executable. A later bump takes another month-end release; the daily ones are deleted after 14 days. No LGPL build for macOS is published, so the release job compiles one: the official FFmpeg source tarball with only the containers and filters Draggy uses, every native video decoder those containers can carry, and dav1d for AV1, all pinned by SHA-256 in `scripts/ffmpeg-pin-macos.json` with the build tools. A bump changes the URLs and hashes there and the version named in `NOTICE` and `scripts/main-licenses.mjs`; check the new tarball's signature on ffmpeg.org first.

The Linux AppImage plays media with the GStreamer plugins inside it and never with the system's. Ubuntu's `gstreamer1.0-libav` links GPL encoders, so the release job builds the plugin from the sources pinned in `scripts/gst-libav-pin-linux.json`, with an LGPL ffmpeg that only decodes. Keep the plugin on the minor version of the runner's GStreamer, and change `NOTICE` and `scripts/main-licenses.mjs` with a bump. The `.deb` and the `.rpm` recommend the distribution's plugin instead.

## The sandbox files

The command sandbox needs files too big for the installers: the Debian guest image (a tarball WSL imports and a disk the
Linux and macOS VMs boot, for amd64 and arm64), libkrun with its complete source, and the macOS guest kernel and
initramfs. Each is pinned by name and SHA-256 in `app/scripts/sandbox-image-pin.json`, `sandbox-krun-pin.json` and
`sandbox-vz-pin.json`.

1. Every `b-N` release carries every file the three pins name. The Release workflow's `sandbox-plan` job copies a
   pin's files from the previous build release when every one of them is there with the pinned name, size and SHA-256.
   A pin whose files are missing there or differ, as after a pin change or in the first build release to carry them,
   is built instead by `sandbox-image.yml`, `sandbox-krun.yml` or `sandbox-vz.yml`, which build each file twice and
   fail unless the builds agree and match the pin. The `sandbox-pins` job then refuses a pin with no hash and any file
   whose size or SHA-256 differs from its pin. The Linux packages bundle the libkrun that run copied or built.
2. Apps download a sandbox file from their own release, `releases/download/b-N/<file>`, after the user agrees. A build
   whose own release does not have it (a development build, a dry run) tries the newest build release next, then the
   release that held it before build releases did (`sandbox-image-*`, `sandbox-krun-*`, `sandbox-vz-*`), and checks the
   file against the pin whichever it came from. `core/crates/tools/src/vm/setup.rs` holds that order;
   `scripts/fetch-krun.sh` does the same for builds made outside the Release workflow.
3. A changed pin's files reach the dev release first. In a dev build the `sandbox-publish` job adds them to
   `build-latest-dev` once they pass their pins, without waiting for the Windows, macOS and Linux jobs, so an app that
   carries the new pin finds them even when one of those jobs fails. The next stable build carries them too. To test a
   pin before it is merged, build the files locally with the `build.sh` in `scripts/sandbox-image/`, `sandbox-krun/` or
   `sandbox-vz/`, then boot them with the VM tests in `core/`: set `DRAGGY_SANDBOX_FILES` to the folder, then run
   `cargo test -p draggy-tools --test vm_linux` with `DRAGGY_KRUN_LAUNCHER` and `DRAGGY_KRUN_LIB_DIR` set, or
   `--test vm_macos` with `DRAGGY_VZ_LAUNCHER` set on a Mac. The install there checks the files against the pin too.
   On Windows, import the built tarball with `wslc import`, set `DRAGGY_WSLC_IMAGE` and run
   `cargo test -p draggy-tools --test vm_wslc`; that route skips the pin check.
   For a new libkrun, put the amd64 tarball in `app/vendor/krun/` before building the app: `fetch-krun.sh`
   keeps a file there that matches the pin.

## Signing the updater

The Tauri updater verifies each update against a minisign public key. The release jobs sign every updater artifact on all three systems with the private key in two repository secrets:

- `TAURI_SIGNING_PRIVATE_KEY`
- `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`

The public key is `plugins.updater.pubkey` in `app/src-tauri/tauri.conf.json`. The private key and its password exist only in the repository secrets. Each build job runs `scripts/verify-update-sig.mjs` on its signed files, so a secret that does not match the public key fails the run before anything is published. A new key pair breaks updates for every install that has the old public key, so rotate it only after a compromise, and ship the new public key in a build signed with the old key first.

The signature is the trust boundary for the Tauri feeds: an update that does not match the public key is refused on every system. Older Electron and GTK installs still check only the SHA-256 in the release, so whoever can write to a release can ship code to them. That is why the workflow holds the only token that publishes, and why `SECURITY.md` says so.

## Where the updates go

Every `b-N` release carries the Tauri feed for each system next to the installers, and each feed links to files in that same release. The app asks for `releases/latest/download/<feed>`, and GitHub serves that file from whichever release is marked Latest, so there is no separate feed release to keep in step.

| Feed | Read by |
|---|---|
| `latest-windows.json` | `tauri.conf.json` |
| `latest-macos.json` | `tauri.macos.conf.json` |
| `latest-linux.json` | `tauri.linux.conf.json` |

The macOS feed lists the universal `.app.tar.gz` under `darwin-x86_64` and `darwin-aarch64`. The Linux feed lists the AppImage under `linux-x86_64` and `linux-x86_64-appimage`, and the packages under `linux-x86_64-deb` and `linux-x86_64-rpm`, the keys `tauri-plugin-updater` 2.14 looks up for each installer type.

Installs that predate Tauri read other files. Electron builds use electron-updater, which reads `latest.yml` on Windows and `latest-linux.yml` on Linux from the Latest release and checks the SHA-512 and size listed there. The Windows job writes `latest.yml` for `draggy_3.0.N_setup.exe`; the site also reads its `version:` line. The Linux job writes `latest-linux.yml` fresh for the AppImage, `.deb` and `.rpm`, and electron-updater picks the file that matches how it was installed. GTK Linux builds read no feed: they list the `b-N` releases through the GitHub API, take the first `.deb` or `.rpm`, and check it against `SHA256SUMS.txt`.

## The dev channel

A push to `main` makes the Release workflow build the dev channel if `app/`, `core/`, `shared/` or the workflow itself
changed since the commit `build-latest-dev` points at. An hourly run does the same check, so a failed build is tried
again. GitHub often starts that run hours late, so nothing relies on its timing. Pushes that arrive while a build runs
share one waiting run, which builds the newest of them. Markdown files, tests, the gallery and the screenshot and debugging
scripts do not count. A running build is never cancelled. The dev build is version `3.0.N-dev.R`, where N is the next
build number and R the workflow run, so it sorts after build N-1 and before build N. `draggy --version` prints
`draggy build N-dev.R`.

It runs the same jobs and checks as a stable build, then replaces the files of one prerelease, `build-latest-dev`:
the sandbox files as soon as they are checked, the installers once every system is built, the `latest-<os>.json` feeds
after them, then the previous dev build's files are deleted and the tag moves to the commit. The prerelease is never marked Latest, so the stable feeds, the Electron bridge feeds and the
sandbox fallback keep reading `b-N` releases. A dev install takes its sandbox files from the prerelease first, since a
pin can change before the next build release.

Installs read the dev feed when Settings, General, "Updates from main" is on (the `mainUpdates` setting, off by
default). Turning it off keeps the dev build until a stable build with a higher number comes out. To build the dev
channel by hand, run Release with `channel` set to `dev`.

## Tags are permanent

The next build number comes from the existing `b-N` tags. Moving or deleting one would hand the same
number out twice, and an installed copy would then treat a different build as the one it already has.
A ruleset named "build tags" blocks updates and deletions of `b-*` tags. A bad build is
fixed by releasing the next number.

## Moving the image engine to a newer build

The image engine is pinned to one stable-diffusion.cpp release, with the SHA-256 of every archive built into the app. It never follows "latest". The pin lives in `core/crates/engine/src/sd_runner.rs`: the Windows and Unix release tags (`WINDOWS_RELEASE`, `UNIX_RELEASE`), the archive names, and their SHA-256 and size. Bumping it is a pull request of its own. Copy the new tag and the digests of every archive from GitHub's published release, update that file, and run `cargo test` in `core/` and `npm run check` in `app/`. Install each runner you can on real hardware before merging.

## The large-model engine

colibri is pinned too. `core/crates/engine/src/colibri_runtime.rs` holds the release (`RELEASE`, currently `v2.0.0`) and builds the download URLs from it. The archives are checked against that release's `SHA256SUMS.txt`. The Windows Python runtime is pinned in the same area (version, URL and SHA-256). Before a release, install colibri on a clean profile, load one catalog model, and confirm that the engine tests in `core/crates/engine/` still match the gateway's flags and its `/health` fields. A newer colibri that renames either is the usual way this breaks. Keep `NOTICE` current when the set of on-demand downloads changes.

## Website updates

The site at draggy.org lives in `websites/www` and the documentation at docs.draggy.org in `websites/docs`. A stable release redeploys draggy.org so it shows the new build. Dev builds do not. Both describe the released app, so update them on release day, not before.

Before running the workflow, make sure:
- the documentation and site pages reflect what changed, in English, French, Spanish, and Russian;
- screenshots and clips match the release interface. Retake them with `npm run shots` and `npm run clips` in `app/`, which write into the docs and website checkouts;
- the privacy policy date is updated if network behavior changed, listing any new endpoints.

For details on how updates apply after install, see the docs' [Installation](https://docs.draggy.org/installation) page.
