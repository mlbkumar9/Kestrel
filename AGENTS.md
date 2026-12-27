# Kestrel contributor notes

## Project layout

- `crates/kestrel-app/` is the Kestrel desktop application: the eframe/egui UI and eframe storage adapter.
- `crates/kestrel-core/` is the UI-independent engine, persisted settings, workers, unit tests and integration fixtures.
- `crates/kestrel-gpui/` is the GPUI desktop shell with local widgets and themes.
- `crates/kestrel-setup/` is Kestrel Setup, the GPUI window of the Windows installer. It shares the theme, widgets and assets of `kestrel-gpui` through `#[path]` and runs the MSI that is appended to its exe (`src/package.rs`).
- `REMUX Python Scripts/` contains the Tkinter, CustomTkinter, CLI, and Flask entrypoints.
- Keep changes to the native app isolated from the existing Python applications unless a task explicitly asks otherwise.

## Native app commands

Run from the repository root:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build -p kestrel-media --release
cargo run -p kestrel-media --release
cargo run -p kestrel-gpui
```

The GPUI Linux shell needs `libxkbcommon-dev`, `libwayland-dev`,
`libxkbcommon-x11-dev`, `libfontconfig1-dev`, and `mesa-vulkan-drivers`.
Run with a valid, user-owned `XDG_RUNTIME_DIR` (mode 0700) and `DISPLAY=:0`.
Without a GPU, set
`VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.x86_64.json`.

`vendor/xattr` patches xattr 0.2.3 for GPUI's zed-async-tar dependency:
use libc's ENODATA instead of ENOATTR on Linux/Android only; keep libc's ENOATTR
on macOS/BSD. Keep its licenses
and exclude it from workspace formatting and linting.

Build GPUI Windows binaries on Windows with `cargo build --release -p kestrel-gpui`
using the MSVC Rust toolchain, Visual Studio C++ build tools, and Windows SDK.
GPUI's build script needs the SDK's `fxc.exe` for release shaders and `rc.exe`
for its default `windows-manifest` feature. A Linux cross-build fails with missing
`shaders_bytes.rs`. No GPUI fork is used. Linux builds stay on Linux.
The MSI is built on Windows with WiX Toolset 3.14 (`scripts/build-msi.ps1`; GitHub's Windows
runners include it). The egui app's Windows exe is built natively on `windows-latest` in
CI/release workflows and can still be cross-built from Linux with
`--target x86_64-pc-windows-gnu` for manual releases; both remain until phase 4
removes egui. Kestrel 4.0 ships the GPUI app as the primary download on every
platform; the egui exe is published only as the secondary
`Kestrel-<tag>-legacy-egui-windows-x64.zip`.

## Conventions and gotchas

- Keep UI work on the eframe thread. Run scans and remux batches on `std::thread` workers and send events over `std::sync::mpsc`; do not add an async runtime or continuous idle repainting.
- Discover `mkvmerge`, `ffmpeg`, and `ffprobe` through `crates/kestrel-core/src/tools.rs`: executable-adjacent bundles, PATH, then platform defaults. Keep tool version probing and Windows process creation there.
- Keep MKVToolNix and FFmpeg stream-copy behavior in `crates/kestrel-core/src/mkv.rs`; use FFprobe metadata when `mkvmerge -J` fails, preserving both MKVToolNix IDs and FFmpeg stream indices.
- Windows child processes must use `CREATE_NO_WINDOW` (`0x08000000`) through `std::os::windows::process::CommandExt`.
- Persist preferences through the core storage trait; the egui app adapts eframe storage. Keep core free of UI dependencies. Keep scans/remux work on `std::thread` workers and report progress over the event channel.
- Release packaging is defined by `.github/workflows/release.yml` and `scripts/package-windows.ps1` / `scripts/package-unix.sh`; Windows packages bundle licensed FFmpeg and MKVToolNix tools, while macOS/Linux use system tools. The GPUI binary is `kestrel-gpui`; packaging renames it to `Kestrel.exe` (Windows zip and MSI), `Kestrel.app/Contents/MacOS/Kestrel` (macOS zip) and `kestrel` (Linux tar.gz). A release tag `vX.Y.Z` needs a `## [X.Y.Z]` heading in `CHANGELOG.md` and a matching `kestrel-gpui` crate version (`scripts/release-notes.sh` enforces both before any build starts).
- The Windows installer is `packaging/windows/`: `kestrel.wxs` (files, shortcuts, upgrade rules) builds an MSI without pages of its own. `scripts/build-setup.ps1` appends it to `kestrel-setup.exe`. Keep the UpgradeCode and the component GUIDs. A new bundled file needs an entry in `kestrel.wxs` and in the list in `build-msi.ps1`. Silent installs (`/qn` for the MSI, `/quiet` for the setup) must keep working. `scripts/test-setup.ps1` clicks at fixed places in the setup window, so change it with the pages. It and `scripts/test-msi-*.ps1` install for real, so run them in CI only.
- `.cargo/config.toml` links the C runtime statically on Windows, so Kestrel starts without the Visual C++ Redistributable.
- Keep track selection and path/argument rules covered by unit tests and JSON fixtures. Keep build output under ignored `target/` directories and screenshots outside the repository.
