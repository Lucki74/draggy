# Sandbox image

`build.sh` builds the Debian guest that the command sandbox will boot: Debian trixie with git, build-essential, python3, Node and npm, for amd64 and arm64. The app does not download or use it yet.

The output is two files per architecture, both compressed with zstd: the root filesystem as a tarball, for example `draggy-sandbox-trixie-20261130-amd64.tar.zst`, and the same files as an ext4 disk, `draggy-sandbox-trixie-20261130-amd64.ext4.zst`. libkrun on Linux and Virtualization.framework on macOS boot the disk. WSL containers on Windows import the tarball as an image with `WslcImportSessionImageFromFile`, which hands the file to Docker's image import.

Everything comes from [app/scripts/sandbox-image-pin.json](../../app/scripts/sandbox-image-pin.json): the snapshot.debian.org timestamp, the package list, the Debian image that runs mmdebstrap, and the name, size and SHA-256 of each built file, with the disk's under `disk`. The build sets `SOURCE_DATE_EPOCH` to the snapshot time, so two builds from the same pin give the same bytes.

## The ext4 disk

The disk is an 8 GiB ext4 file system holding the same files as the tarball. The build makes it inside the builder container with the pinned Debian's own `mke2fs -d`, from the tarball it has just built, so users do not need an `mke2fs` that reads tarballs. That takes e2fsprogs 1.47.1 or later built with libarchive, which Ubuntu 24.04, Debian 12 and Homebrew do not have.

It uses Debian trixie's default ext4 features (`has_journal ext_attr resize_inode dir_index filetype extent 64bit flex_bg sparse_super large_file huge_file dir_nlink extra_isize metadata_csum metadata_csum_seed orphan_file`), which the guest kernels of both backends read. Its UUID and directory hash seed are fixed in `build.sh`, and `mke2fs` takes its timestamps from `SOURCE_DATE_EPOCH`, so it is as reproducible as the tarball.

Setup should use it like this:

1. Download `draggy-sandbox-<suite>-<date>-<arch>.ext4.zst` from the build release and check its size and SHA-256 against `<arch>.disk` in the pin.
2. Unpack it with `zstd -d --sparse <file> -o root.ext4`. With `--sparse`, zstd writes the empty part of the file system as holes, so the disk takes about 800 MB on disk. Without it, zstd 1.5.5 (Ubuntu 24.04) and 1.5.7 write all 8 GiB.
3. Give `root.ext4` to the VM backend.

For the 20261130 snapshot:

| | amd64 | arm64 |
| --- | --- | --- |
| `.ext4.zst` | 154 MB | 148 MB |
| `root.ext4`, apparent size | 8 GiB | 8 GiB |
| `root.ext4`, on disk with `--sparse` | 808 MB | 783 MB |

To check a disk by hand, run `e2fsck -fn root.ext4`; it reports no errors and leaves the file alone.

## Build

You need Docker and Node. The build runs mmdebstrap as root inside a privileged container, so it works without sudo for any user who can run Docker. Build on a machine of the target architecture.

```bash
bash scripts/sandbox-image/build.sh amd64 out
sha256sum out/*.zst
```

It prints the unpacked and compressed sizes. Each file must stay under 500 MB compressed.

## Check that the build is reproducible

The Sandbox image workflow (`.github/workflows/sandbox-image.yml`) builds each architecture twice in separate jobs, on `ubuntu-24.04` and `ubuntu-24.04-arm`, and fails when the two hashes differ or when a hash differs from the pin. It runs on pull requests that touch the pipeline, by hand from the Actions tab, and inside a Release run whose previous build release lacks the pinned files. Its `sandbox-image` artifact holds the tarballs, the disks and `SHA256SUMS.txt`.

To compare by hand, build twice into two folders and compare the hashes.

## Update the pin

1. Change `snapshot` to a newer timestamp, or change `packages`.
2. Empty the `file`, `size` and `sha256` fields of both architectures and of their `disk`, so the workflow skips the pin check.
3. Run the workflow on the branch. The Compare step prints the file name, size and SHA-256 of each file, the disk's under `<arch>.disk`.
4. Write them into the pin. The next run then checks every build against it.

## Publish

The Release workflow attaches both tarballs and both disks to every `b-N` release, copied from the previous build release or, after a pin change, built with this workflow, so nothing is published by hand. Until the next build release, build the files locally and set a sandbox up from them with `draggy sandbox install --from <folder>`. See "The sandbox files" in [RELEASING.md](../../RELEASING.md). Earlier images were published as `sandbox-image-<snapshot>` releases, which apps still try last until they are deleted.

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
