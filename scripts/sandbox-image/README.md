# Sandbox image

`build.sh` builds the Debian guest that the command sandbox boots, Debian trixie for amd64 and arm64, in three tiers of pre-loaded tools:

- `minimal`: git, build-essential, python3, Node and npm. Node is the official build pinned under `node` in the pin, in `/usr/local`, because trixie's own `nodejs` is 20 and cannot run TypeScript files. Every tier gets it. Minimal still lists Debian's `nodejs` and `npm`, which stay because dropping them would change Minimal's pinned files. Standard and Full leave them out, because `/usr/local/bin` comes first on PATH and they would go unused.
- `standard`: Minimal plus pandoc, ffmpeg, ImageMagick, Tesseract, SQLite and Python libraries for data, charts and documents.
- `full`: Standard plus LibreOffice without its GUI, Graphviz and more fonts.

The user picks a tier in Setup, in Settings or with `draggy sandbox tier <tier>`, and the app downloads only that tier. A tier whose files are not pinned yet shows as not published and cannot be picked.

The output is two files per architecture, both compressed with zstd: the root filesystem as a tarball, for example `draggy-sandbox-trixie-20261209-amd64.tar.zst`, and the same files as an ext4 disk, `draggy-sandbox-trixie-20261209-amd64.ext4.zst`. Standard and Full put the tier in the name, as in `draggy-sandbox-standard-trixie-20261209-amd64.ext4.zst`; Minimal keeps the name it had before tiers. libkrun on Linux and Virtualization.framework on macOS boot the disk. WSL containers on Windows import the tarball as an image with `WslcImportSessionImageFromFile`, which hands the file to Docker's image import.

Everything comes from [app/scripts/sandbox-image-pin.json](../../app/scripts/sandbox-image-pin.json): the snapshot.debian.org timestamp, the Debian image that runs mmdebstrap, and under `tiers.<tier>` each tier's package list and the name, size and SHA-256 of each built file, at `tiers.<tier>.<arch>` with the disk's under `disk`.

Standard and Full also carry `/etc/draggy-tools.json`, which names the tier, the snapshot and the sorted package list. Minimal has no such file, so its bytes stay the same as before tiers. The app tells the model which packages its tier pre-loads from the pin, not from this file. The build sets `SOURCE_DATE_EPOCH` to the snapshot time, so two builds from the same pin give the same bytes.

## The ext4 disk

The disk is an 8 GiB ext4 file system holding the same files as the tarball. The build makes it inside the builder container with the pinned Debian's own `mke2fs -d`, from the tarball it has just built, so users do not need an `mke2fs` that reads tarballs. That takes e2fsprogs 1.47.1 or later built with libarchive, which Ubuntu 24.04, Debian 12 and Homebrew do not have.

It uses Debian trixie's default ext4 features (`has_journal ext_attr resize_inode dir_index filetype extent 64bit flex_bg sparse_super large_file huge_file dir_nlink extra_isize metadata_csum metadata_csum_seed orphan_file`), which the guest kernels of both backends read. Its UUID and directory hash seed are fixed in `build.sh`, and `mke2fs` takes its timestamps from `SOURCE_DATE_EPOCH`, so it is as reproducible as the tarball.

Setup should use it like this:

1. Download the chosen tier's `.ext4.zst` from the build release and check its size and SHA-256 against `tiers.<tier>.<arch>.disk` in the pin.
2. Unpack it with `zstd -d --sparse <file> -o root.ext4`. With `--sparse`, zstd writes the empty part of the file system as holes, so the disk takes about 1 GB on disk. Without it, zstd 1.5.5 (Ubuntu 24.04) and 1.5.7 write all 8 GiB.
3. Give `root.ext4` to the VM backend.

For Minimal at the 20261209 snapshot:

| | amd64 | arm64 |
| --- | --- | --- |
| `.ext4.zst` | 193 MB | 186 MB |
| `root.ext4`, apparent size | 8 GiB | 8 GiB |
| `root.ext4`, on disk with `--sparse` | 1051 MB | 1026 MB |

To check a disk by hand, run `e2fsck -fn root.ext4`; it reports no errors and leaves the file alone.

## Build

You need Docker and Node. The build runs mmdebstrap as root inside a privileged container, so it works without sudo for any user who can run Docker. Build on a machine of the target architecture.

```bash
bash scripts/sandbox-image/build.sh amd64 out            # minimal
bash scripts/sandbox-image/build.sh amd64 out standard
sha256sum out/*.zst
```

It prints the unpacked and compressed sizes. Each file must stay under 500 MB compressed.

## Check that the build is reproducible

The Sandbox image workflow (`.github/workflows/sandbox-image.yml`) builds each tier for each architecture twice in separate jobs, on `ubuntu-24.04` and `ubuntu-24.04-arm`, and fails when the two hashes differ or when a hash differs from the pin. A tier whose pin fields are empty skips the pin check. It runs on pull requests that touch the pipeline, for every tier; by hand from the Actions tab, for every tier, the pinned ones or one tier; and inside a Release run whose previous build release lacks the pinned files, for the pinned tiers only, so a tier not published yet costs a release nothing. Its `sandbox-image` artifact holds the tarballs, the disks and `SHA256SUMS.txt`.

To compare by hand, build twice into two folders and compare the hashes.

## Update the pin

1. Change `snapshot` to a newer timestamp, or change a tier's `packages`.
2. Empty the `file`, `size` and `sha256` fields of both architectures and of their `disk` in every tier the change touches, so the workflow skips the pin check. A new snapshot touches all three.
3. Run the workflow on the branch. The Compare step prints the file name, size and SHA-256 of each file under its key, `tiers.<tier>.<arch>` and `tiers.<tier>.<arch>.disk`.
4. Write them into the pin. The next run then checks every build against it.

To publish Standard or Full for the first time, do steps 3 and 4 for that tier alone. Once its files are pinned, the Release workflow ships them, the app offers the tier, and Setup preselects Standard for a new sandbox. A sandbox set up before keeps its tier.

## Publish

The Release workflow attaches the tarballs and disks of every pinned tier to every `b-N` release, copied from the previous build release or, after a pin change, built with this workflow, so nothing is published by hand. Until the next build release, build the files locally and set a sandbox up from them with `draggy sandbox install --from <folder>`. See "The sandbox files" in [RELEASING.md](../../RELEASING.md). Earlier images were published as `sandbox-image-<snapshot>` releases, which apps still try last until they are deleted.

## Boot it with libkrun (Linux)

Core's Linux backend (`core/crates/tools/src/vm/krun.rs`) boots the image as an ext4 root disk. Its tests in `core/crates/tools/tests/vm_krun.rs` are skipped unless three variables are set:

- `DRAGGY_KRUN_LIB_DIR`: a folder holding `libkrun.so.1` (1.19.8) and `libkrunfw.so.5` (5.6.2). Without root, take them from Fedora's RPMs: `docker run --rm -v $PWD:/out fedora:latest sh -c 'cd /out && dnf download libkrun libkrunfw && for r in *.rpm; do rpm2archive - < $r | tar -xz; done'`, then use `usr/lib64`.
- `DRAGGY_KRUN_ROOT_DISK`: the published disk unpacked as in [The ext4 disk](#the-ext4-disk), `root.ext4`.
- `DRAGGY_KRUN_LAUNCHER`: `draggy-sandbox` built from `app/sandbox` with `cargo build --release`.

The network-on tests reach example.com and python.org through the host proxy, so they need the internet but nothing installed.

The user needs access to `/dev/kvm`.

## Boot it with Virtualization.framework (macOS)

Core's macOS backend (`core/crates/tools/src/vm/vz.rs`) boots the arm64 image as an ext4 root disk on Apple silicon, with the same shares, proxy and git protection as the Linux backend: the guest has no network device, and with the network on its commands reach public addresses only through the host's proxy. Its tests in `core/crates/tools/tests/vm_vz.rs` are skipped unless four variables are set:

- `DRAGGY_VZ_LAUNCHER`: `draggy-sandbox` built from `app/sandbox` with `cargo build --release`, then signed ad hoc with the virtualization entitlement: `codesign --force --sign - --entitlements app/sandbox/vz.entitlements app/sandbox/target/release/draggy-sandbox`. Without the entitlement the framework refuses to start a VM.
- `DRAGGY_VZ_KERNEL` and `DRAGGY_VZ_INITRAMFS`: the arm64 kernel `Image` and `initramfs.cpio.gz` that [scripts/sandbox-vz](../sandbox-vz/README.md) builds. The initramfs `/init` mounts the root disk and starts the agent, as libkrun's own init does on Linux.
- `DRAGGY_VZ_ROOT_DISK`: the arm64 disk unpacked as in [The ext4 disk](#the-ext4-disk), `root.ext4`. Each test VM boots its own writable clone of it, which APFS makes at once, so the file itself is never written.

The network-on tests reach example.com and python.org through the host proxy, and `network_off_has_no_relay_and_no_way_out` looks up example.com on the host to show the guest cannot reach it, so those tests need the internet but nothing installed; the others need no network. Each test VM gets 512 MiB, so run them a few at a time on a small Mac: `cargo test -p draggy-tools --test vm_vz -- --test-threads=4`.
