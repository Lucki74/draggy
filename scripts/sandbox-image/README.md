# Sandbox image

`build.sh` builds the Debian guest that the command sandbox will boot: Debian trixie with git, build-essential, python3, Node and npm, for amd64 and arm64. The app does not download or use it yet.

The output is one root filesystem tarball per architecture, compressed with zstd, for example `draggy-sandbox-trixie-20261130-amd64.tar.zst`. libkrun on Linux and Virtualization.framework on macOS boot it as a root filesystem. WSL containers on Windows import it as an image with `WslcImportSessionImageFromFile`, which hands the file to Docker's image import.

Everything comes from [app/scripts/sandbox-image-pin.json](../../app/scripts/sandbox-image-pin.json): the snapshot.debian.org timestamp, the package list, the Debian image that runs mmdebstrap, and the name, size and SHA-256 of each built file. The build sets `SOURCE_DATE_EPOCH` to the snapshot time, so two builds from the same pin give the same bytes.

## Build

You need Docker and Node. The build runs mmdebstrap as root inside a privileged container, so it works without sudo for any user who can run Docker. Build on a machine of the target architecture.

```bash
bash scripts/sandbox-image/build.sh amd64 out
sha256sum out/*.tar.zst
```

It prints the unpacked and compressed sizes. Each file must stay under 500 MB compressed.

## Check that the build is reproducible

The Sandbox image workflow (`.github/workflows/sandbox-image.yml`) builds each architecture twice in separate jobs, on `ubuntu-24.04` and `ubuntu-24.04-arm`, and fails when the two hashes differ or when a hash differs from the pin. It runs on pull requests that touch the pipeline and by hand from the Actions tab. Its `sandbox-image` artifact holds both tarballs and `SHA256SUMS.txt`.

To compare by hand, build twice into two folders and compare the hashes.

## Update the pin

1. Change `snapshot` to a newer timestamp, or change `packages`.
2. Empty the `file`, `size` and `sha256` fields of both architectures, so the workflow skips the pin check.
3. Run the workflow on the branch. The Compare step prints the file name, size and SHA-256 of each architecture.
4. Write them into the pin. The next run then checks every build against it.

## Publish

Run the workflow by hand on `main` with `publish` checked. It creates a release named `sandbox-image-<snapshot>` with both tarballs and `SHA256SUMS.txt`, and never marks it Latest, because installed apps read their update feeds from the latest release.

## Boot it with libkrun (Linux)

Core's Linux backend (`core/crates/tools/src/vm/krun.rs`) boots the image as an ext4 root disk. Its tests in `core/crates/tools/tests/vm_krun.rs` are skipped unless three variables are set:

- `DRAGGY_KRUN_LIB_DIR`: a folder holding `libkrun.so.1` (1.19.8) and `libkrunfw.so.5` (5.6.2). Without root, take them from Fedora's RPMs: `docker run --rm -v $PWD:/out fedora:latest sh -c 'cd /out && dnf download libkrun libkrunfw && for r in *.rpm; do rpm2archive - < $r | tar -xz; done'`, then use `usr/lib64`.
- `DRAGGY_KRUN_ROOT_DISK`: the image as ext4, made without root: `zstd -d draggy-sandbox-trixie-*-amd64.tar.zst -o root.tar && mke2fs -t ext4 -d root.tar root.ext4 4G` (e2fsprogs 1.47.1 or later reads the tarball with its owners).
- `DRAGGY_KRUN_LAUNCHER`: `draggy-sandbox` built from `app/sandbox` with `cargo build --release`.

The network-on tests also need `DRAGGY_KRUN_PASST`: the [passt](https://passt.top/) binary, which gives the guest the host's network apart from its loopback addresses. Install it with `sudo apt install passt` and use `/usr/bin/passt`. A copy unpacked elsewhere does not work on Ubuntu 23.10 and later: its AppArmor profile only covers `/usr/bin/passt`, and without it passt cannot create the namespaces it sandboxes itself in.

The user needs access to `/dev/kvm`.
