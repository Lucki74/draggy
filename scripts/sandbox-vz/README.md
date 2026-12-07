# Sandbox kernel for macOS

`build.sh` builds the two files Virtualization.framework needs to boot the [sandbox image](../sandbox-image/README.md) on Apple silicon: Debian's arm64 kernel as a raw `Image`, and `initramfs.cpio.gz`. The app and the CLI download them from the release the pin names, after the user agrees, and check each against the pin (`core/crates/tools/src/vm/macos.rs`). The build is arm64 only; Intel Macs are not covered.

The kernel is the `vmlinuz` from Debian's `linux-image-arm64` package, unchanged. Debian builds the virtio block, vsock and entropy drivers and ext4 as modules, so the initramfs carries them with busybox-static and `/init`, which:

1. mounts `/proc`, `/sys`, `/sys/fs/cgroup`, `/dev`, `/dev/pts` and `/dev/shm` and links `/dev/fd`, as libkrun's init does on Linux, then loads those modules (python3 waits about 5 seconds for entropy without virtio-rng);
2. mounts `/dev/vda` as the root, read-only or read-write as `ro` or `rw` on the kernel command line says, a tmpfs at `/mnt`, and the `agent` virtiofs share at `/mnt/agent`, read-only;
3. brings up loopback, where the agent's proxy relay listens; the guest has no network device, so there is nothing else to set up;
4. switches to the root and runs `pid1.py` as PID 1, which starts `/usr/bin/python3 /mnt/agent/agent.py` with the arguments core wrote to `/mnt/agent/args.json` (a JSON array of strings), reaps orphans, and powers the VM off when the agent exits.

The host boots it with the fixed command line `console=hvc0 loglevel=4 panic=-1 <ro|rw>`; nothing from the caller reaches the kernel. `panic=-1` restarts a guest whose kernel panics, where the default would leave it spinning.

A disk that has been booted `rw` does not boot `ro` again: no VM unmounts it cleanly, so its ext4 journal stays unfinished and a read-only device cannot replay it. Core boots the disk its caller names, writable or not as the caller says, so a caller that boots a disk `rw` must give each VM its own copy and not boot that copy `ro` later.

Everything comes from [app/scripts/sandbox-vz-pin.json](../../app/scripts/sandbox-vz-pin.json): the snapshot.debian.org timestamp (the image's), the name of this kernel build, the exact kernel and busybox package versions, the Debian image that runs the build, and the size and SHA-256 of each built file. The build fixes file modes, owners, times and order in the archive and compresses with `gzip -n`, so two builds from the same pin give the same bytes.

## Build

You need Docker and Node. Packages are only downloaded and unpacked, never installed, so the build needs no arm64 host or emulation.

```bash
bash scripts/sandbox-vz/build.sh out
sha256sum out/Image out/initramfs.cpio.gz
```

## Check that the build is reproducible

The Sandbox kernel workflow (`.github/workflows/sandbox-vz.yml`) builds twice in separate jobs and fails when the two builds differ or when a hash differs from the pin. It runs on pull requests that touch the pipeline, by hand from the Actions tab, and inside a Release run whose previous build release lacks the pinned files. Its `sandbox-vz` artifact holds both files and `SHA256SUMS.txt`.

To check by hand, build and compare each file's size and SHA-256 with the pin.

## Update the pin

1. Change `snapshot` to match the image pin. At the new snapshot, take the kernel package that `linux-image-arm64` depends on and the `busybox-static` version, and write both into `packages`.
2. Set `release` to `sandbox-vz-<snapshot>-<n>`: `n` starts at 1 for a new snapshot and goes up by one whenever the files change on the same snapshot, such as after an edit to `init` or `pid1.py`. Apps keep the files in a folder of that name and the first ones were published as a release of that name, so every change of a hash needs a new name.
3. Set the `size` of both files to 0 and empty their `sha256`, so the workflow skips the pin check.
4. Run the workflow on the branch. The Compare step prints the size and SHA-256 of each file.
5. Write them into the pin. The next run then checks every build against it.

## Publish

The Release workflow attaches both files to every `b-N` release, copied from the previous build release or, after a pin change, built with this workflow, so nothing is published by hand. See "The sandbox files" in [RELEASING.md](../../RELEASING.md).
