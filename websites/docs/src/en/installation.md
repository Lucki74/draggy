---
title: "Installation"
description: "What you need, getting past the first-run warning, and how updates arrive."
section: start
---

## What you need

A computer that can run [quantized](doc:glossary#quantization) language models. A graphics card is optional. It usually makes answers faster.

- Windows 10 or 11 (64-bit), macOS 14 Sonoma or newer (Apple silicon only), or 64-bit Linux with WebKitGTK 4.1, such as Ubuntu 24.04 or Fedora 40.
- Memory: at least 4 GB for LFM3 1.7B. Recommended: 16 GB for MiniCPM 5 15B, 32 GB for Qwen 4 35B.
- Free disk space of 1.5 times the model's size: about 1.7 GB for the smallest model, 14 GB for MiniCPM 5 15B and 54 GB for Qwen 4 35B.
- Graphics card: optional. Recommended: 8 GB of video memory with at least 16 GB of system memory. On macOS, unified memory is used automatically.

## Installing

Download the installer or package for your operating system from [the download page](site:download) or the [GitHub releases page](https://github.com/Lucki74/draggy/releases/latest):

> [!PLATFORMS]
> - Windows: Run `draggy_3.0.N_setup.exe`. It installs for your user account only, into `%LOCALAPPDATA%\Programs\Draggy`. Windows SmartScreen may stop the installer, because the build is not signed with a developer certificate yet. Select More info, then choose Run anyway. On a first install, when WSL is missing, the installer also installs it for the command [sandbox](doc:permissions#sandbox): Windows asks for administrator rights, and the sandbox works after a restart.
> - macOS: Download the `.zip` for Macs with Apple silicon. Unzip it and move Draggy to Applications. The app is signed ad hoc and not notarized, so the first open needs System Settings → Privacy & Security → Open Anyway. Alternatively, run `xattr -dr com.apple.quarantine /Applications/Draggy.app` in Terminal.
> - Linux: Install the .deb with `sudo apt install ./file.deb`, or the .rpm with `sudo dnf install ./file.rpm`. For the AppImage, run `chmod +x` on it, then start it. The packages need WebKitGTK 4.1.

Each release carries a `SHA256SUMS.txt` file, if you would rather check than trust.

## The first launch

Setup picks a model that fits your hardware and asks you to confirm it. The download starts when you continue past the model step, and it comes from Hugging Face. The first model is between about 1 GB and 57 GB on most machines, depending on the hardware.

When you send your first message, Draggy loads the model into memory. On later launches the model stays on disk until a prompt is sent, so opening the app is instant.

## Updates

Windows, macOS and Linux all use the Tauri updater with a signed update feed. Draggy checks at launch and every six hours after that. An update found at launch installs in the small startup window, and Draggy restarts into the new version. **Start without updating** opens Draggy right away instead. If the check gets no answer within a few seconds, Draggy starts anyway. An update found later waits in Settings, General, under Updates, with its release day, its download size when the feed gives one, and its release notes. Nothing downloads until you choose **Install and restart**; **Later** folds the offer away until Draggy restarts. **Check for updates** on the same page looks right away and shows the reason when a check fails. While an update waits, **Update to latest version** in the title bar opens that page. The page also lists the version of Draggy, its core, the local engine and the sandbox image. The local engine updates on its own: at most every three days, and whenever you check, Draggy looks for a newer llama.cpp build that GitHub published a checksum for. When the engine is not in use, Draggy downloads and tests the build in the background, switches to it and deletes the old one. While the engine is in use, the update waits for a later check. It keeps the kind of build you have (a CUDA engine stays CUDA and a working ROCm engine stays ROCm), except that a Vulkan or CPU engine moves to CUDA once an NVIDIA driver is present, and a release without a matching build is skipped. With **Auto-update at startup** turned off there, Draggy still checks but installs nothing at launch and downloads no engine build by itself; a newer engine build is shown on the Updates page with an **Install** button. Starting a local model still replaces an engine build that cannot use your graphics card, whether that setting is on or off. Builds run from source do not update.

**Channel** on the same page picks **Releases**, the numbered builds, or **Main (dev builds)**, which installs the latest dev build from `main` as soon as it is out.

To remove Draggy, see [Uninstalling](doc:privacy#uninstalling) on the privacy page.
