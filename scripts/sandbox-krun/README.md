# Sandbox libkrun

`build.sh` builds the two libraries that the Linux command sandbox boots its VM with: libkrun, the virtual machine monitor, and libkrunfw, which carries the guest Linux kernel. The app does not download or use them yet.

The output is one tarball per architecture, compressed with zstd, for example `draggy-krun-1.19.8-5.6.4-amd64.tar.zst`. It holds `libkrun.so.1`, `libkrunfw.so.5` and the three licence texts below. Next to it the build writes the source tarball, `draggy-krun-src-1.19.8-5.6.4.tar.zst`, the same for both architectures; see the licence section.

Everything comes from [app/scripts/sandbox-krun-pin.json](../../app/scripts/sandbox-krun-pin.json): the upstream commit of each library, the kernel source tarball and its SHA-256, the Rust image that compiles them, the snapshot.debian.org timestamp for the other tools, and the name, size and SHA-256 of each built file, the source tarball included. The build sets `SOURCE_DATE_EPOCH` to the snapshot time and strips both libraries, so two builds from the same pin give the same bytes.

## What is built

- libkrun 1.19.8 with `BLK=1 NET=1`: virtio-fs and vsock (always on), virtio-block for the root disk and virtio-net, which the sandbox no longer uses (dropping `NET=1` needs a new pin). GPU, sound, input, SEV, TDX and the AWS Nitro variant stay off, so the library links only glibc and not virglrenderer, PipeWire, X11, Vulkan or libva as distribution builds do.
- libkrunfw 5.6.4 with its own kernel config, kernel 6.12.115. libkrun 1.19.8 loads `libkrunfw.so.5` by name, so libkrunfw 6, which bumps the soname and builds from a moving branch, does not fit.

libkrunfw cannot skip the kernel build: its library is the compiled kernel wrapped in C. The build compiles the kernel from the pinned tarball with the config upstream ships.

## Build

You need Docker and Node. Build on a machine of the target architecture.

```bash
bash scripts/sandbox-krun/build.sh amd64 out
sha256sum out/*.tar.zst
```

## Check that the build is reproducible, update the pin, publish

These work as for the guest image (see [../sandbox-image/README.md](../sandbox-image/README.md)), with the Sandbox libkrun workflow (`.github/workflows/sandbox-krun.yml`) and its `sandbox-krun` artifact. The Release workflow copies both libraries and the source tarball from the previous build release, or builds them with it after a pin change, bundles the amd64 libraries in the Linux packages and attaches all three files to every `b-N` release. `app/scripts/fetch-krun.sh` fetches the amd64 tarball for builds made elsewhere. To move to newer libraries, change the commits, versions and kernel tarball with its SHA-256, empty the `file`, `size` and `sha256` fields of both architectures and the source, and run the workflow on the branch.

## Network on

The guest has no network device, with the network on or off. With it on, the guest agent listens on the guest's `127.0.0.1:3128` and carries each connection over vsock to a unix socket in the VM's private folder, where the proxy in core (`core/crates/tools/src/vm/proxy.rs`) answers it. The proxy resolves names on the host and connects only to public addresses: loopback, private, link-local and carrier-grade NAT ranges and the host's own addresses get a `403`, so the LAN, Docker and libvirt bridges and VPN interfaces stay closed.

Commands get `HTTP_PROXY`, `HTTPS_PROXY` and their lowercase forms, so only tools that honor proxy variables get out: curl, wget, pip, npm, cargo, apt and git over HTTPS. ssh, ping, raw sockets and programs that ignore the variables reach nothing. Network on needs nothing installed on the host.

## Licences and shipping

| File | Licence |
| --- | --- |
| `libkrun.so.1` | Apache-2.0 (`LICENSE-libkrun-Apache-2.0`) |
| `libkrunfw.so.5` | LGPL-2.1-only (`LICENSE-libkrunfw-LGPL-2.1-only`) |
| the Linux kernel inside `libkrunfw.so.5` | GPL-2.0-only (`LICENSE-linux-GPL-2.0-only`) |

What this means for the app:

- Ship both as separate shared libraries next to the launcher and load them at run time, never linked statically. LGPL-2.1 then leaves the app's own licence alone, as long as a user can swap in their own `libkrunfw.so.5`.
- Ship the licence texts with the app, for example in its third-party notices.
- The kernel is GPL-2.0 object code and libkrunfw is LGPL-2.1, so each release that ships them must also give their complete source. Every `b-N` release carries it as `draggy-krun-src-<libkrun version>-<libkrunfw version>.tar.zst`, built by `build.sh` from exactly what it compiled: libkrunfw at the pinned commit with its kernel configs, the kernel tarball as downloaded (in `libkrunfw/tarballs/`), libkrun at the pinned commit, `build.sh` itself and a `SOURCES.txt` listing each input's URL, commit or SHA-256. The pin records its SHA-256 and the workflow checks it like the libraries, so no written offer is needed. The release that bundles the libraries carries the tarball next to the packages.
