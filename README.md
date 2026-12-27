<p align="center">
  <img src="assets/logo/mosaic-rhythm.png" alt="Mosaic, the #10 Rhythm icon" width="112" height="112">
</p>

<h1 align="center">Mosaic</h1>

<p align="center">
  A read-only library for the footage on your phone, camera and drives, on macOS, Linux and Windows,<br>
  and a shared workspace where an AI agent proposes clips and you decide.
</p>

Plug in an iPhone, an Android phone or an external drive and browse it over USB without importing anything.
Your agent watches the clips and writes its picks and reasons into the workspace. With auto-approval on, which is the
default, it then copies those originals to your computer and renders the video. Turn it off and the agent waits until
you approve in Mosaic. Either way, only approved originals are copied, and the agent edits from those copies.

## Your devices are never written to

- The device code in [`src-tauri/src/devices/`](src-tauri/src/devices) and
  [`scripts/iphone_afc_helper.py`](scripts/iphone_afc_helper.py) can list, stat and read. It has no write,
  rename or delete path, and tests fail if one appears.
- Clips stream from the device through a token-protected server on `127.0.0.1`, using HTTP range requests.
- An approved copy goes into `.mosaic/selected_media/` and is checked with SHA-256.
- Storage cleanup only accepts paths inside Mosaic's own folders on this computer.
- Auto-approval never changes any of this. It only decides who approves a copy to your computer.

## Supported devices

| Device | Connection | Notes |
| --- | --- | --- |
| iPhone, iPad | AFC through `pymobiledevice3` | Unlock it and tap Trust This Computer. Linux also needs `usbmuxd`. |
| Android, USB debugging on | ADB | Streams any part of a clip. |
| Android, USB debugging off | MTP through `libmtp` | Cannot seek, so Mosaic buffers the one clip you play in `.mosaic/temp_cache/`. No video thumbnails. |
| USB drives, SD cards | `/Volumes` on macOS, `/media`, `/run/media` and `/mnt` on Linux, removable drive letters on Windows | Opened read-only. |
| A folder on this computer | Local folder | Useful for trying Mosaic without a phone. |

## The app

The interface is the V2 Calm design: strict monochrome, in Pure Black, Soft Carbon, Pure White or Soft Paper,
so the only color on screen comes from your footage. Details such as the inspector, logs and codec data stay
hidden until you ask for them. The wireframes are in [`design/wireframes/`](design/wireframes/DESIGN_PLAN.md).

| Tab | What it is for |
| --- | --- |
| Library | Every file on the active device, by date or by folder, under All, Photos, Videos, Audio and Others. |
| AI Picks (⌘2) | Review scenes, play highlights, leave notes, remove picks, use Approve All or switch Auto-Approve. |
| Selected (⌘3) | See which selected files still need copying and open verified local copies. |
| Outputs | Finished videos. |
| Storage | Every byte Mosaic keeps on this computer. |

On Linux and Windows, shortcuts use Ctrl instead of ⌘.

Above the files, the Library shows how much space the open folder or device uses and how it splits between photos,
videos, audio and other files. Click a type to see only those files. In the sidebar, each folder shows its total
size. Audio plays straight from the device like video does. Small text files and the first page of a PDF open in
the preview.

Storage shows the thumbnail cache (150 MB cap by default) and the `temp_cache/`, `selected_media/` and `output/`
folders in the project's `.mosaic/` folder. You can delete one file, clear one group or clear everything. By
default Mosaic also empties `.mosaic/temp_cache/` after a render completes and when you quit. You can turn both
off in Settings.

## Set up

Every system needs Node.js with pnpm, Rust, Python 3, [uv](https://docs.astral.sh/uv/) and FFmpeg. Android support is
optional: `adb` for phones with USB debugging on, `libmtp` for the others.

**macOS** (13 or later, with Xcode Command Line Tools)

```bash
brew install ffmpeg
brew install --cask android-platform-tools   # optional, ADB
brew install libmtp                          # optional, MTP fallback
swift build -c release --package-path helpers/iccore
```

**Linux** (Ubuntu or Debian shown)

```bash
sudo apt install build-essential curl file libssl-dev libwebkit2gtk-4.1-dev libxdo-dev \
  libayatana-appindicator3-dev librsvg2-dev
sudo apt install ffmpeg python3 usbmuxd
sudo apt install adb mtp-tools               # optional, Android
```

A server without a desktop can skip the first command and use [headless mode](#headless-mode).

**Windows** (10 or later, with the Microsoft C++ Build Tools and WebView2)

```powershell
winget install Gyan.FFmpeg
winget install Python.Python.3.12
winget install Google.PlatformTools          # optional, ADB
```

An iPhone on Windows also needs the Apple Devices app or iTunes, which install Apple's USB driver.

**Then, on every system**

```bash
uv tool install pymobiledevice3==11.84.0
pnpm install
python3 scripts/media-bridge check-tools     # py -3 on Windows
```

`check-tools` detects the system and lists what is missing, with the install command for that system. It covers FFmpeg
and the filters used for titles, subtitles, HDR and sound, device tools, photo converters, transcription tools and
fonts. System Health in the app shows the same kind of report.

## Develop, test and build

```bash
# If your shell does not already have these (macOS and Linux)
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"

pnpm tauri dev                  # run the app with live reload

pnpm test && pnpm build         # frontend tests, types and build
(cd src-tauri && cargo clippy --all-targets -- -D warnings && cargo test)
python3 scripts/tests/test_bridge.py
./helpers/iccore/.build/release/mosaic-iccore health   # macOS only
```

Build on the system you are building for:

```bash
pnpm tauri build --bundles app           # macOS: src-tauri/target/release/bundle/macos/Mosaic.app
pnpm tauri build --bundles deb,appimage  # Linux: src-tauri/target/release/bundle/
pnpm tauri build --bundles nsis          # Windows: src-tauri/target/release/bundle/nsis/
```

The tests use simulated phones, so no device has to be connected. The builds are not signed or notarized. They still
use the FFmpeg and `pymobiledevice3` installed on the computer.

## Headless mode

Headless mode runs Mosaic without a window: the same device access, media server and workspace, for a Linux box that is
always on or a session over SSH. It does not need WebKit or a display.

```bash
media-bridge headless start --workspace .
media-bridge headless status --workspace .
media-bridge headless stop --workspace .
```

These use the `mosaic-headless` program. From this repository, `pnpm headless` builds and runs it in the foreground. An
installed desktop build can do the same with `mosaic --headless`.

Only one Mosaic runs at a time, either the desktop app or headless mode. A second one refuses to start. An agent that
started headless mode asks you at the end whether to close it or keep it running.

## Working with an agent

Opening a project folder in Mosaic creates what an agent needs to work there. Codex CLI, Claude Code,
Antigravity, OpenCode and anything else that reads `AGENTS.md` can use it. The agent guides stay at the root,
where those tools look for them. Everything else is in `.mosaic/`, so any folder can be a project, including a
code repository. Add `.mosaic/` to that repository's `.gitignore`. By default, the workspace is the T3 Code project
folder itself, and Open Project Workspace opens it.

```text
your-project/
├── AGENTS.md               rules for the agent
├── CLAUDE.md               link to AGENTS.md
├── .agents/skills/media-curator/SKILL.md    the method
├── .claude/skills/media-curator/SKILL.md    the same, for Claude Code
└── .mosaic/
    ├── temp_cache/         frames, audio, render scratch
    ├── selected_media/     verified copies of approved originals
    ├── output/             finished videos
    ├── selection.json      picks and your decisions
    ├── status.json         live progress and coverage
    ├── settings.json       settings that agents can read, such as auto-approval
    ├── manifest.json       project name and creation date
    ├── bridge.json         address and token of the running app (secret)
    └── state.lock          keeps the app and media-bridge from writing at once
```

File managers can hide `.mosaic/`. Use Reveal in Finder, Show in Files or Show in Explorer in Mosaic. You can also show
hidden files with Command-Shift-Period in Finder or Ctrl+H in most Linux file managers.

1. Open a project in Mosaic and connect a device.
2. Click Copy Prompt and paste the prompt into your agent.
3. The agent checks its tools, scans the clips and writes its picks. Mosaic updates as it works. With auto-approval on,
   it goes straight to step 6. You can still remove a pick or leave a note at any time.
4. With auto-approval off, open **AI Picks** (⌘2) in the same project. **Approve** accepts one pick. In **All** or **Needs Review**,
   **Approve All (N)** accepts the N pending picks in one step. Remove anything you want to exclude first.
   Previously approved, added and removed items keep their status. Click **Approved** to undo an individual
   approval. Approval alone does not copy files or start an edit.
5. Use **Copy Render Prompt** when ready. Paste it into the agent to render only the selected sources.
   **Pull Approved** is optional if you want verified originals on this computer before you disconnect the device.
6. The agent verifies copies with `media-bridge pull-approved`, renders into `.mosaic/output/` and clears
   `.mosaic/temp_cache/`. **Storage** shows temporary data, copied originals and outputs separately.

Scan coverage measures the ranges extracted for analysis. The agent reports which frames and audio it
reviewed. Storyboard video and audio times describe source ranges. Overlays, freezes and overlapping
audio can change the final runtime.

### Auto-approval

**Auto-Approve AI Picks** is on by default. Agents then approve the picks they propose, copy verified originals into
`.mosaic/selected_media/` and render without waiting for you. Picks you removed stay removed. Turn it off to review
every pick before anything is copied.

Change it in **Settings › Agent Bridge**, in the **AI Picks** toolbar, or from a terminal. Open windows update at once:

```bash
media-bridge settings --workspace .                      # show the current settings
media-bridge settings --workspace . --auto-approve off   # or on
```

Agents are told to change it only when you ask them to. Devices stay read-only in both modes.

### Agent guides

Existing files are never overwritten, so you can edit a project's `AGENTS.md`. The originals are
[`templates/AGENTS.md`](templates/AGENTS.md) and [`templates/SKILL.md`](templates/SKILL.md).

### `media-bridge`

[`scripts/media-bridge`](scripts/media-bridge) is the command line agents use to reach devices. It prints JSON,
needs only Python 3 and FFmpeg, and works with or without the app running. Put it on your `PATH` once so agents
find it from any project folder:

```bash
# macOS and Linux
mkdir -p ~/.local/bin
ln -s "$PWD/scripts/media-bridge" ~/.local/bin/media-bridge
```

On Windows, run it through Python: `py -3 scripts\media-bridge devices`.

Agents also find it without the link if the project folder is this repository, sits inside it, or if Mosaic is installed
in the usual place for the system.

```bash
media-bridge check-tools
media-bridge settings --workspace .
media-bridge headless status --workspace .
media-bridge devices
media-bridge list --device <id> --kind video --limit 100
media-bridge set-status --workspace . --state analyzing --new-scan --total 42
media-bridge extract-frames --workspace . --device <id> --path DCIM/102APPLE/IMG_4821.MOV
media-bridge pull-approved --workspace .
media-bridge clean-temp --workspace .
media-bridge --help
```

Replace 42 with the number of items in scope. Use `--new-scan` once for a fresh review. Resuming a scan
or checking a highlight again uses the existing coverage. On drives and local folders, Mosaic checks the
first 512 bytes of `.ts` files to distinguish TypeScript text from transport stream video.

## Code layout

| Path | Contents |
| --- | --- |
| `src/` | React and TypeScript interface |
| `src-tauri/` | Rust backend: devices, media server, workspace, storage |
| `scripts/` | `media-bridge`, the iPhone helper and their tests |
| `helpers/iccore/` | Swift ImageCaptureCore probe |
| `templates/` | Agent files copied into each project |

[`ARCHITECTURE.md`](ARCHITECTURE.md) has the data formats, commands, events and HTTP routes that these parts share.
