# Changelog

## [4.3.0] - 2026-12-27

Kestrel 4.3 can encode to a target VMAF, scores finished files, and shows the size and time of every job.

### Added
- Target VMAF. With an x265 or SVT-AV1 encoder, the Video tab can aim for a VMAF score instead of a CRF. Kestrel test-encodes samples of the source, picks a CRF that just reaches the score and encodes the file with it. A size limit, which counts the audio too, stops a job that would come out too large. Activity shows every CRF that was tested and its score. For SDR video, or HDR tone-mapped to SDR.
- Quality table. With "Score the finished file with VMAF" ticked on the Video tab, Kestrel measures each whole file after its encode. Activity then has a **Quality** view that lists the length, size, average VMAF and the 75%, 25% and 1% scores of every file. Copy and Export include the table.
- Encode details. The Queue shows the output size, its share of the original and the time taken for each job, and the expected size while a job runs. Activity lists every job since the start and opens each one: size, space saved, time, average speed and frame rate, and source against output (bit rate, duration, video, audio, subtitles). Copy and Export include these details.
- Kestrel Setup for Windows, one `setup.exe` with a window in the style of the app. It shows what Kestrel does, the licences, the install folder and the shortcuts, and can open Kestrel at the end. It finds an older Kestrel, suggests its folder and replaces it, keeping settings and presets. FFmpeg and MKVToolNix are included. The MSI stays available for silent installs.
- A failed job shows the reason in its Queue row
- "Show details" in a Queue row's menu opens the job in Activity
- Closing the window during a run asks whether to keep the queue running or to stop it

### Changed
- Jobs added or retried while the queue runs start when the current jobs are through
- The engine, the existing-file choice and dry run are kept with each job when it is queued. Dry run no longer applies to encodes.
- Remux writes to a `converted` folder next to each source when no destination is set. With a destination, files added with a folder keep their subfolders.
- FFmpeg, FFprobe and MKVToolNix are looked up in the background, so the window is usable sooner
- The search box sits on the left, right after the page name, and stays there on every page and while the queue runs
- In windows narrower than 1340 px the sidebar folds to icons. Ctrl+B opens it.

### Fixed
- Kestrel starts on Windows PCs that do not have the Visual C++ Redistributable
- Kestrel no longer shows an empty window before the app appears
- VMAF, PSNR, SSIM and XPSNR read too low when source and encode were in different containers, such as MP4 and MKV. Their timestamps are rounded differently, so some frames were compared with a neighbouring frame.
- "Stop" in a row's menu stops only that job. It used to end the run for jobs that were waiting.
- A job stopped or removed while it waited no longer runs anyway
- Closing Kestrel during an encode stops FFmpeg and mkvmerge and deletes the partial file
- mkvmerge warnings and errors reach Activity
- Command lines and messages in Activity belong to the right job when two files share a name, and are no longer marked as errors because of a word in them
- The ETA of a two-pass encode counts both passes
- "Save as" adds the container's extension when it is missing
- "Reveal output" and "Open output folder" find outputs that were renamed because the name was taken
- Cancelling the chapter or preset file picker no longer keeps Kestrel polling in the background
- Activity shows local time on macOS and Linux
- In small windows the Transcode tabs, quality controls and preset row fit, and the Start, Remux and Add to queue buttons stay in view while their panel scrolls
- Long names, paths and settings in list boxes, the top bar and the Queue table end in an ellipsis instead of being cut off
- A text box that is not being edited shows the start of a long text, such as a track title, instead of its end
- Long paths in notifications wrap instead of running out of the window
- A file name that contains a line break no longer crashes Kestrel when a list or text box shows it
- The video encoder is no longer marked "(not available)" while Kestrel is still detecting encoders

## [4.2.0] - 2026-12-18

Kestrel 4.2 draws quality metrics frame by frame and fixes display faults left over from 4.1.

### Added
- Per-frame graph on the Metrics page: one line per encode for VMAF, PSNR, SSIM or XPSNR. Ctrl and the mouse wheel (or the buttons) zoom, dragging moves along the clip, a double click shows the whole clip, and the legend gives each file's score at the frame under the pointer. Click a file in the legend to hide its line. Long clips keep their lowest and highest frames at every zoom level, so a single bad frame stays visible. The graph draws the first 8 files of a run; the table and the CSV files cover all of them.
- Library and Transcode show a frame of each video instead of a blank tile

### Changed
- HDR sources are labelled `HDR10` or `HLG` instead of `HDR`

### Fixed
- The Remux file picker and the track table always show the same file after the Library selection changes
- The video encoder list has room for long names such as `H.265 (QSV) (not available)`
- The Remux track table keeps its codec, title and order columns readable, and scrolls sideways in a narrow window
- Long file names in the Library and Transcode lists end in an ellipsis, and the Library shows the full name in a tooltip
- Long lists in the Library and the Remux track table scroll to their last row instead of being cut off at the window height
- The Library table scrolls sideways in a narrow window, so every column stays readable
- Preview and thumbnail files are readable only by the current user on macOS and Linux
- The Fast decode label on the Video tab is no longer cut off

## [4.1.1] - 2026-11-21

### Changed
- Documentation screenshots retaken for 4.1 at the display's native resolution, with close-ups of the Metrics results, the source chips, the track editor and the path fields

### Fixed
- The top bar shows the running version instead of a fixed 4.0

## [4.1.0] - 2026-11-21

Kestrel 4.1 adds video quality metrics, bundles the Inter typeface and tests upgrades from 4.0.0 in CI.

### Added
- Metrics page: VMAF, PSNR, SSIM and XPSNR of one or more encodes against a reference, measured with FFmpeg's `libvmaf`, `psnr`, `ssim` and `xpsnr` filters. Choose the reference and the encodes, switch metrics on or off, pick the VMAF model (Auto uses the 4K model for a 2160p reference) and measure only a part of the clips by start and length. The results table shows VMAF mean, minimum and 1% low, PSNR, SSIM and XPSNR per file. Export a per-frame CSV for each file, one summary CSV, and the lowest-scoring frames as PNG images. Every FFmpeg command is kept in a collapsible log and in Activity. The metric choices, the model and the worst-frame count are remembered between runs; 4.0 settings files load unchanged.
- CI installs the published 4.0.0 MSI, writes settings and a user preset, upgrades it with the MSI built from the current commit, and checks the result (`scripts/test-msi-upgrade.ps1`)

### Changed
- Inter 4.1 is now bundled (Regular, Medium, SemiBold, Bold), so weights render from real faces instead of synthesized ones
- Metadata chips and numbers use Inter with tabular figures, so digits line up
- Monospace (JetBrains Mono) is used only for command lines and logs
- The Metrics page and its sidebar entry no longer say "coming in 4.1"

### Fixed
- Upgrading with the Windows installer no longer leaves Kestrel without `Kestrel.exe` and its bundled tools. The 4.0 installers recorded no file versions, so an upgrade kept the old files while planning and then deleted them with the old version. If a 4.0.x upgrade left Kestrel broken, run the 4.1.0 installer again or reinstall.
- The video codec column in the Library keeps enough width for labels such as `HEVC 10b 3840x2160 HDR` and shows the full label in a tooltip
- The Destination field (Remux) and Folder field (Transcode) show a long path as `start...end` while they are not focused, with the full path in a tooltip

## [4.0.2] - 2026-11-21

### Changed
- The Windows zip and installer bundle FFmpeg 9.1 (gyan.dev full build) instead of FFmpeg 9.0.2 (BtbN), and MKVToolNix 103.0 instead of 99.0
- Windows packaging checks the SHA-256 of both tool downloads before bundling them
- The Windows zip and installer are about 50 MB larger, because the gyan.dev build of FFmpeg includes more libraries

## [4.0.1] - 2026-11-20

### Fixed
- The Windows installer (.msi) no longer fails with error 2229; the 4.0.0 installer was built with wixl 0.106, whose Upgrade table Windows Installer cannot load

### Removed
- The legacy Tauri + React app (`REMUX_Tauri/`); no release built it, and its dependencies carried most of the repository's open security alerts

## [4.0.0] - 2026-11-19

Kestrel 4.0 is a new desktop app (`kestrel-gpui`, built with GPUI) on a reworked `kestrel-core`. The egui app, the Tauri app and the Python scripts stay in the repository as legacy entry points.

### Added
- GPUI desktop app with Library, Remux, Transcode, Queue, Activity, Metrics and Settings pages, dark, light and system themes, a command palette (`Ctrl K`) and shortcuts (`Ctrl O`, `Ctrl Enter`, `Ctrl 1` to `Ctrl 6`)
- Remux track editor: keep or drop tracks, edit language, title, default and forced flags per file, with language chips for batches
- External subtitle (SRT, ASS, SSA, VTT, SUP) and audio files added to a remux, with language guessed from the file name; timing offset and character set support in both engines
- Container compatibility checks for MKV, MP4, MOV and WebM with warnings before tracks are dropped
- Transcode controls modelled on HandBrake: Summary, Dimensions, Filters, Video, Audio, Subtitles, Chapters and Tags tabs
- Video encoders x264, x265 (8, 10 and 12-bit), SVT-AV1, libaom, VP9 and hardware NVENC, QSV, AMF, VideoToolbox and VAAPI, detected from the installed FFmpeg with a test encode for hardware
- Constant quality and average bitrate rate control, two-pass encoding, encoder presets, tune, profile, level, fast decode and advanced options
- Crop (automatic, conservative, custom), resolution limit, anamorphic, modulus, borders, rotation and flip
- Detelecine, deinterlace (Yadif, Bwdif, Decomb), denoise (NLMeans, HQDN3D), chroma smooth, sharpen, deblock, colourspace conversion and grayscale
- HDR10 pass-through with x265 and tone-mapping to SDR
- Per-track audio settings with passthru rules, mixdown, sample rate, bitrate, gain and DRC
- Subtitle import, burn-in behaviours (including a foreign audio approximation), default track choice and forced-only filtering
- Chapter renaming with CSV import and export, and descriptive tags
- Queue with job snapshots, pause, stop, retry and reveal output; Activity log with copy and export
- Built-in presets (Change tracks only, Same quality smaller file, Play anywhere, Archive AV1, Web WebM, and a hardware HEVC preset when available) and user presets
- Size estimate from sample encodes
- Transcode preview: a 15, 30 or 60 second segment encoded with the current settings, with its size, bitrate, extrapolated full size, a Play preview button and source against encoded stills
- Remux page: per added file Offset (ms), and a Charset menu with 11 charsets for text subtitles
- Remux page: up and down buttons to reorder source and added tracks
- Added audio and subtitle files are probed with ffprobe, so `.mka` and `.thd` files show their real codec
- Presets: rename, duplicate, delete (with confirmation), and import and export as JSON from the sidebar preset menu and the Save as area; built-in presets stay read-only
- Top bar: sidebar toggle (`Ctrl B`), back and forward (`Alt Left`, `Alt Right`, mouse buttons 4 and 5), breadcrumb, a search field that opens the command palette (`Ctrl K`), a queue pill with progress, file, percentage, ETA and pause (done or failed for 10 seconds afterwards), an activity bell with an unread badge for warnings and errors, a theme toggle, Add media, Start queue and Pause, and themed window controls
- Release packaging: per tag a Windows zip with bundled FFmpeg and mkvmerge, a Windows MSI, a standalone Windows exe, macOS zips for Apple silicon and Intel (ad-hoc signed), a Linux tar.gz, the legacy egui zip, and `SHA256SUMS.txt`
### Changed
- Remux jobs stay lossless: audio the container cannot hold is dropped with a warning instead of being converted
- Transcode outputs get unique names when sources share a file stem
- Encoder listing times out after 15 seconds and reports detection failures
- Settings Parallel jobs, Process priority and Keep the source file's dates are applied to the queue and the tools

### Known limits
- macOS and Linux builds are untested; the macOS zips are ad-hoc signed, so Gatekeeper prompts on first launch
- The Metrics page is a placeholder until 4.1
- The Library codec label can be truncated, and the Folder and Destination field can be clipped

## [3.0.2] - 2026-11-03

### Fixed
- The Windows installer (.msi) no longer fails with error 2229; the 3.0.0 and 3.0.1 installers could not be installed
- Upgrading from the LangMux 1.0.0 installer (.msi) no longer leaves its Start Menu, desktop and uninstall shortcuts behind
- The banner offering to remove a LangMux 1.0.0 setup.exe installation now disappears once the removal has finished, and the removal also clears the registry key that installer left behind

## [3.0.1] - 2026-11-02

### Fixed
- Adding a parent folder without subfolders no longer brings back files you removed from a subfolder source
- The Windows executable now shows the Kestrel icon in Explorer and the Start Menu

## [3.0.0] - 2026-11-02

LangMux is now Kestrel.

### Added
- Multi-step native workflow for source selection, conversion settings, and queue management
- Configurable video, audio, and subtitle processing with presets and per-job snapshots
- Frame preview, output-size estimates, and detailed queue progress reporting
- Windows installer upgrade support for earlier MSI releases and in-app cleanup of older per-user installs

## [2.0.0] - 2026-10-30

### Added
- Native Rust (eframe/egui) desktop app with a refined dark interface
- FFmpeg stream-copy remux engine alongside MKVToolNix
- FFprobe metadata fallback when MKVToolNix identification is unavailable
- Windows release bundles with FFmpeg and MKVToolNix command-line tools
- Cross-platform Linux, macOS, and Windows builds and GitHub releases

## [1.0.0] - 2025-10-18

### Added
- GUI version
- CLI version with Rich library
- Batch processing
- Language selection
- Auto-detect
- Dry run mode
- Real-time progress tracking
- Cross-platform support

### Technical Details
- Python 3.7+ support
- MKVToolNix integration
- Threading support

### Dependencies
- Rich library
- Tkinter

### Documentation Updates
- Improved documentation for better understanding

### Supported Platforms
- Windows
- macOS
- Linux

### Planned Future Enhancements
- Multi-threading support
- Presets for common configurations
- Standalone executables
- Support for additional formats
- Web interface for easier access
- Detailed logging features
- Track selection capabilities
- Codec conversion functionality