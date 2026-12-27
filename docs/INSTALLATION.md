# Installation

How to get Kestrel 4.0 running, and which tools it needs. Back to the [README](../README.md).

## Kestrel 4.0

Download Kestrel 4.3 from the [v4.3.0 release](https://github.com/mlbkumar9/Kestrel/releases/tag/v4.3.0), or build it from source (below). Each tag publishes these files:

| File | What it is |
|---|---|
| `Kestrel-v4.3.0-windows-x64-setup.exe` | [Installer](#windows-setup) with FFmpeg and MKVToolNix included. |
| `Kestrel-v4.3.0-windows-x64.zip` | Unzip and run `Kestrel.exe`. Bundles FFmpeg and mkvmerge in `tools`. |
| `Kestrel-v4.3.0-windows-x64.msi` | The same installation without setup pages, for [silent installs](#silent-install). |
| `Kestrel-v4.3.0-windows-x64.exe` | The program alone, without tools. |
| `Kestrel-v4.3.0-macos-aarch64.zip`, `-macos-x86_64.zip` | Ad-hoc signed, so Gatekeeper prompts on first launch. FFmpeg and MKVToolNix come from the system. |
| `Kestrel-v4.3.0-linux-x64.tar.gz` | FFmpeg and MKVToolNix come from the system. |
| `Kestrel-v4.3.0-legacy-egui-windows-x64.zip` | The earlier egui app. |
| `SHA256SUMS.txt` | Checksums for every file above. |

The Windows setup, zip and MSI need no separate FFmpeg or MKVToolNix install. The other downloads need them on `PATH`.

## Windows setup

Open `Kestrel-v4.3.0-windows-x64-setup.exe`. Setup shows what Kestrel does, the licences, the install folder and the shortcuts, then installs Kestrel for all users of the computer. [Installing on Windows](guides/installing-on-windows.md) has a picture of every page.

- **Requirements:** 64-bit Windows 11. Setup also accepts Windows 10 version 1903 or later, where Kestrel is untested. FFmpeg and MKVToolNix are part of the file and go into Kestrel's own `tools` folder. Nothing is downloaded, and other copies of these tools are left alone.
- **Update:** open the new setup file. It finds the installed Kestrel, suggests the same folder and replaces it. If you stop it, the old version is put back. Settings and presets are in `%APPDATA%\kestrel` and are kept.
- **Repair or remove:** open the same setup file again, or remove Kestrel in Windows Settings, Apps, Installed apps.

The file is not signed, so Windows may warn about an unknown publisher.

### Silent install

To install without a window, for example on several computers, run one of these from an administrator terminal:

```bat
Kestrel-v4.3.0-windows-x64-setup.exe /quiet
msiexec /i Kestrel-v4.3.0-windows-x64.msi /qn
```

Both add the Start menu shortcut only.

| | Setup | MSI |
|---|---|---|
| Another folder | `/folder "D:\Apps\Kestrel"` | `INSTALLFOLDER="D:\Apps\Kestrel"` |
| Desktop shortcut too | `/desktop` | `ADDLOCAL=ALL` |
| Remove Kestrel | `/uninstall` instead of `/quiet` | `/x` instead of `/i` |

Both return the exit codes of Windows Installer: 0 for success, 3010 when Windows must restart, and another number after a failure.

## Tools

| Tool | Needed for |
|---|---|
| FFmpeg and FFprobe | Transcodes, MP4, MOV and WebM output, and probing every file that is not Matroska |
| MKVToolNix (`mkvmerge`) | Optional engine for MKV to MKV remuxes |

Install them with your package manager or from the project sites:

- Windows: an FFmpeg build such as the ones on <https://www.gyan.dev/ffmpeg/builds/>, and MKVToolNix from <https://mkvtoolnix.download>.
- macOS: `brew install ffmpeg mkvtoolnix`.
- Ubuntu or Debian: `sudo apt install ffmpeg mkvtoolnix`.

FFmpeg builds differ in which encoders they include. Use a full build if you want x265, SVT-AV1, libaom, VP9 or hardware encoders. See [Troubleshooting](guides/troubleshooting.md#an-encoder-is-missing-or-unavailable).

### Where Kestrel looks

For each of `ffmpeg`, `ffprobe` and `mkvmerge`:

1. Next to the Kestrel executable, then in a `tools` folder beside it, then one and two folder levels below `tools`.
2. Every folder on `PATH`.
3. Platform defaults:
   - Windows: `C:\Program Files\MKVToolNix` (mkvmerge only).
   - macOS: `/Applications/MKVToolNix-*.app` (mkvmerge only), then `/opt/homebrew/bin` and `/usr/local/bin`.
   - Linux: `/usr/bin` and `/usr/local/bin`.

Settings shows what it found. Restart Kestrel, or press **Re-detect tools**, after you install something. Verify from a terminal:

```sh
ffmpeg -version
ffprobe -version
mkvmerge --version
```

## Build from source

Requirements: Git, Rust 1.92 or newer (install with rustup), and the platform toolchain below.

### Windows 11

- The MSVC Rust toolchain (`stable-x86_64-pc-windows-msvc`).
- Visual Studio C++ build tools and the Windows SDK. GPUI's build script needs the SDK's `fxc.exe` (release shaders) and `rc.exe` (the default Windows manifest).

```sh
git clone https://github.com/mlbkumar9/Kestrel.git
cd Kestrel
cargo build --release -p kestrel-gpui
target\release\kestrel-gpui.exe
```

### Linux

Install `libxkbcommon-dev`, `libwayland-dev`, `libxkbcommon-x11-dev`, `libfontconfig1-dev` and `mesa-vulkan-drivers`. Run in a graphical session with a user-owned `XDG_RUNTIME_DIR` (mode 0700) and `DISPLAY` set. Without a GPU, set `VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.x86_64.json`.

```sh
cargo run --release -p kestrel-gpui
```

You cannot cross-build the Windows GPUI binary from Linux: the build fails with a missing `shaders_bytes.rs`, because the shader compiler is a Windows tool. Kestrel uses upstream GPUI, not a fork. Linux builds are untested for 4.0.

### macOS

Building from source is untested for 4.0. Use the release zip.

### Opening files from the command line

```sh
kestrel-gpui movie.mkv other.mp4
```

### Checks

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Installer tests

`scripts/build-msi.ps1` builds the MSI with WiX Toolset 3.14 from `packaging/windows/`. `scripts/build-setup.ps1` puts that MSI into the setup window (`crates/kestrel-setup`), which gives the single setup.exe. Three scripts check it in `.github/workflows/ci.yml`, each on a `windows-latest` runner:

- `scripts/test-msi-features.ps1`: silent install, upgrade and removal with placeholder files. An upgrade keeps the folder and the chosen shortcuts, a failed upgrade puts the old version back, and an older installer is refused.
- `scripts/test-msi-upgrade.ps1`: silent upgrade from the published v4.0.0 MSI. One Kestrel remains, at the new version, and the settings file and a user preset are unchanged.
- `scripts/test-setup.ps1`: clicks through Kestrel Setup for a new install, a repair, a removal and an update of the published v4.2.0 MSI. It also cancels, stops an update half way, and runs the silent options. The pictures of the pages are in the `setup-test` artifact.

The scripts install and remove Kestrel for real, so run them only on a throwaway machine. The MSI UpgradeCode stays `{E110F64D-5C3D-5E2D-9B02-53217F2CAEA5}`.

## Earlier releases (3.x)

The v3.0.x releases on <https://github.com/mlbkumar9/Kestrel/releases> ship the egui app:

- **Windows MSI**: installs Kestrel with bundled FFmpeg and MKVToolNix for all users. It may ask for administrator approval.
- **Windows ZIP**: extract the whole archive and keep the `tools` folder beside `kestrel.exe`.
- **Windows EXE**: install FFmpeg and MKVToolNix separately.
- **macOS and Linux**: binaries that use tools installed on the system.

See [Legacy tools](LEGACY.md) for the egui app and the Python scripts.
