<p align="center">
  <img src="assets/logo/mosaic-rhythm.png" alt="Mosaic, the #10 Rhythm icon" width="112" height="112">
</p>

<h1 align="center">Mosaic</h1>

<p align="center">
  A read-only macOS library for the footage on your phone, camera and drives,<br>
  and a shared workspace where an AI agent proposes clips and you decide.
</p>

Plug in an iPhone, an Android phone or an external drive and browse it over USB without importing anything.
Your agent watches the clips, writes its picks and reasons into the workspace, and waits. You approve in
Mosaic. Only approved originals are copied to the Mac, and the agent edits from those copies.

## Your devices are never written to

- The device code in [`src-tauri/src/devices/`](src-tauri/src/devices) and
  [`scripts/iphone_afc_helper.py`](scripts/iphone_afc_helper.py) can list, stat and read. It has no write,
  rename or delete path, and tests fail if one appears.
- Clips stream from the device through a token-protected server on `127.0.0.1`, using HTTP range requests.
- An approved copy goes into `selected_media/` and is checked with SHA-256.
- Storage cleanup only accepts paths inside Mosaic's own folders on this Mac.

## Supported devices

| Device | Connection | Notes |
| --- | --- | --- |
| iPhone, iPad | AFC through `pymobiledevice3` | Unlock it and tap Trust This Computer. |
| Android, USB debugging on | ADB | Streams any part of a clip. |
| Android, USB debugging off | MTP through `libmtp` | Cannot seek, so Mosaic buffers the one clip you play in `temp_cache/`. No video thumbnails. |
| USB drives, SD cards | macOS volume | Opened read-only. |
| A folder on this Mac | Local folder | Useful for trying Mosaic without a phone. |

## The app

The interface is the V2 Calm design: strict monochrome, in Pure Black, Soft Carbon, Pure White or Soft Paper,
so the only color on screen comes from your footage. Details such as the inspector, logs and codec data stay
hidden until you ask for them. The wireframes are in [`design/wireframes/`](design/wireframes/DESIGN_PLAN.md).

| Tab | What it is for |
| --- | --- |
| Library | Everything on the active device, by date or by folder. |
| AI Picks | The agent's proposals with reasons and highlights. Approve, remove or leave a note. |
| Selected | Approved clips and their verified copies. |
| Outputs | Finished videos. |
| Storage | Every byte Mosaic keeps on this Mac. |

Storage shows the thumbnail cache (150 MB cap by default), `temp_cache/`, `selected_media/` and `output/`. You
can delete one file, clear one group or clear everything. By default Mosaic also empties `temp_cache/` after a
render completes and when you quit. You can turn both off in Settings.

## Set up

You need an Apple Silicon Mac with macOS 13 or later, Xcode Command Line Tools, Node.js with pnpm, Rust and
[uv](https://docs.astral.sh/uv/).

```bash
brew install ffmpeg
uv tool install pymobiledevice3==11.84.0

# Optional, for Android
brew install --cask android-platform-tools   # ADB
brew install libmtp                          # MTP fallback

pnpm install
swift build -c release --package-path helpers/iccore
```

System Health in the app lists anything that is missing, with the command to install it.

## Develop, test and build

```bash
# If your shell does not already have these
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"

pnpm tauri dev                  # run the app with live reload

pnpm typecheck && pnpm build    # frontend
(cd src-tauri && cargo clippy --all-targets -- -D warnings && cargo test)
python3 scripts/tests/test_bridge.py
./helpers/iccore/.build/release/mosaic-iccore health

pnpm tauri build --bundles app  # src-tauri/target/release/bundle/macos/Mosaic.app
```

The tests use simulated phones, so no device has to be connected. The build is not notarized. It still uses
the `ffmpeg` and `pymobiledevice3` installed on the Mac.

## Working with an agent

Opening a project folder in Mosaic creates what an agent needs to work there. Codex CLI, Claude Code,
Antigravity, OpenCode and anything else that reads `AGENTS.md` can use it.

```text
your-project/
├── AGENTS.md           rules for the agent (CLAUDE.md links to it)
├── .agents/skills/media-curator/SKILL.md    the method, also in .claude/skills/
├── selection.json      picks and your decisions
├── status.json         live progress and coverage
├── temp_cache/         frames, audio, render scratch
├── selected_media/     verified copies of approved originals
└── output/             finished videos
```

1. Open a project in Mosaic and connect a device.
2. Click Copy Prompt and paste the prompt into your agent.
3. The agent scans the clips and writes its picks. Mosaic updates as it works.
4. Review AI Picks, then tell the agent you are done.
5. The agent copies the approved clips, renders into `output/` and clears `temp_cache/`.

Existing files are never overwritten, so you can edit a project's `AGENTS.md`. The originals are
[`templates/AGENTS.md`](templates/AGENTS.md) and [`templates/SKILL.md`](templates/SKILL.md).

### `media-bridge`

[`scripts/media-bridge`](scripts/media-bridge) is the command line agents use to reach devices. It prints JSON,
needs only Python 3 and FFmpeg, and works with or without the app running. Put it on your `PATH` once so agents
find it from any project folder:

```bash
mkdir -p ~/.local/bin
ln -s "$PWD/scripts/media-bridge" ~/.local/bin/media-bridge
```

Agents also find it without the link if the project folder sits inside this repository, or if `Mosaic.app` is in
`/Applications`.

```bash
media-bridge devices
media-bridge list --device <id> --kind video --limit 100
media-bridge extract-frames --workspace . --device <id> --path DCIM/102APPLE/IMG_4821.MOV
media-bridge pull-approved --workspace .
media-bridge --help
```

## Code layout

| Path | Contents |
| --- | --- |
| `src/` | React and TypeScript interface |
| `src-tauri/` | Rust backend: devices, media server, workspace, storage |
| `scripts/` | `media-bridge`, the iPhone helper and their tests |
| `helpers/iccore/` | Swift ImageCaptureCore probe |
| `templates/` | Agent files copied into each project |

[`ARCHITECTURE.md`](ARCHITECTURE.md) has the data formats, commands, events and HTTP routes that these parts share.
