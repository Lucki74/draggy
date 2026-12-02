# Sandbox kernel for macOS

`build.sh` builds the two files Virtualization.framework needs to boot the [sandbox image](../sandbox-image/README.md) on Apple silicon: Debian's arm64 kernel as a raw `Image`, and `initramfs.cpio.gz`. The app does not download or use them yet. The build is arm64 only; Intel Macs are not covered yet.

The kernel is the `vmlinuz` from Debian's `linux-image-arm64` package, unchanged. Debian builds the virtio block, network, vsock and entropy drivers, ext4 and overlayfs as modules, so the initramfs carries them with busybox-static and `/init`, which:

1. loads those modules (python3 waits about 5 seconds for entropy without virtio-rng);
2. mounts `/dev/vda` as the root, read-only or read-write as `ro` or `rw` on the kernel command line says, a tmpfs at `/mnt`, and the `agent` virtiofs share at `/mnt/agent`;
3. when a network interface exists, gets a DHCP lease and writes `resolv.conf` into a tmpfs overlay on `/etc`, so the root disk stays as built; with none, it sets up nothing but loopback;
4. switches to the root and runs `pid1.py` as PID 1, which starts `/usr/bin/python3 /mnt/agent/agent.py <port>` with the port from `draggy.port=<n>`, reaps orphans, and powers the VM off when the agent exits.

The host boots it with the command line `console=hvc0 loglevel=4 panic=-1 <ro|rw> draggy.port=<n>`. `panic=-1` restarts a guest whose kernel panics, where the default would leave it spinning.

Two limits to know about. The DHCP lease is taken once and never renewed, so a VM with the network on should not outlive the lease, an hour on macOS. And a disk that has been booted `rw` does not boot `ro` again: no VM unmounts it cleanly, so its ext4 journal stays unfinished and a read-only device cannot replay it.

Everything comes from [app/scripts/sandbox-vz-pin.json](../../app/scripts/sandbox-vz-pin.json): the snapshot.debian.org timestamp (the image's), the exact kernel and busybox package versions, the Debian image that runs the build, and the size and SHA-256 of each built file. The build fixes file modes, owners, times and order in the archive and compresses with `gzip -n`, so two builds from the same pin give the same bytes.

## Build

You need Docker and Node. Packages are only downloaded and unpacked, never installed, so the build needs no arm64 host or emulation.

```bash
bash scripts/sandbox-vz/build.sh out
sha256sum out/Image out/initramfs.cpio.gz
```

## Check that the build is reproducible

The Sandbox kernel workflow (`.github/workflows/sandbox-vz.yml`) builds twice in separate jobs and fails when the two builds differ or when a hash differs from the pin. It runs on pull requests that touch the pipeline and by hand from the Actions tab. Its `sandbox-vz` artifact holds both files and `SHA256SUMS.txt`.

To check by hand, build and compare each file's size and SHA-256 with the pin.

## Update the pin

1. Change `snapshot` to match the image pin. At the new snapshot, take the kernel package that `linux-image-arm64` depends on and the `busybox-static` version, and write both into `packages`.
2. Set the `size` of both files to 0 and empty their `sha256`, so the workflow skips the pin check.
3. Run the workflow on the branch. The Compare step prints the size and SHA-256 of each file.
4. Write them into the pin. The next run then checks every build against it.

## Publish

Run the workflow by hand on `main` with `publish` checked. It creates a release named `sandbox-vz-<snapshot>` with both files and `SHA256SUMS.txt`, and never marks it Latest, because installed apps read their update feeds from the latest release.
