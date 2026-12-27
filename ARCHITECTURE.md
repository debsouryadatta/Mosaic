# Mosaic — Production Architecture & Shared Contracts

All modules (Tauri v2 Rust backend, headless server, React + TypeScript frontend, iPhone AFC helper, Swift ImageCaptureCore helper, `media-bridge` CLI, and Agent templates) MUST conform to these exact contracts.

Mosaic runs on macOS, Linux and Windows, as a desktop app or without a window. [Section 7](#7-platforms) lists what differs per system and [section 8](#8-headless-mode-and-the-single-instance-rule) covers headless mode.

---

## 1. Non-Negotiable Core Guarantees
1. **100% Read-Only USB Layer:** Zero write, delete, rename, move, or mutate operations exist anywhere in `src-tauri/src/devices/` or `scripts/iphone_afc_helper.py` or `helpers/iccore/`. All file opens on USB devices use read-only flags (`"r"` / `OpenOptions::new().read(true)`). This holds on every system, in desktop and headless mode, and with auto-approval on or off.
2. **Zero Permanent Bulk Copying:** Browsing, thumbnails, and video playback NEVER copy full media files to permanent storage. Only approved files are copied into `<workspace>/.mosaic/selected_media/` (with SHA-256 checksum verification). Files are approved by the user, or by `write-selection` while the user has `autoApprove` on.
3. **Complete Storage & Cleanup Transparency:**
   - Every byte Mosaic stores on the computer falls into 3 explicit buckets tracked live in `StorageInventory`:
     1. `thumbnail_cache`: Bounded LRU thumbnail cache (default `150 MB` cap, configurable `50–500 MB`, stored in app cache dir).
     2. `temp_cache`: `<workspace>/.mosaic/temp_cache/` (agent extracted frames, audio WAVs, Android MTP single-clip buffers). Auto-cleared after render completes (when enabled) and on app quit (when enabled).
     3. `permanent_data`: `<workspace>/.mosaic/selected_media/` (copied approved originals) and `<workspace>/.mosaic/output/` (final rendered videos), plus workspace JSON metadata.
   - The dedicated **`Storage`** sidebar tab shows all 3 buckets live and supports deleting individual files or clearing each bucket independently (or purging all local project data with confirmation) — NEVER touching any USB device.
   - Any clear/delete immediately syncs all views (`Library`, `AI Picks`, `Selected`, `Outputs`, `Storage`, `StatusBar`, `Settings`) and updates `.mosaic/status.json`.
4. **Anti-Memory-Leak Rules:**
   - Virtualized gallery & list via `@tanstack/react-virtual`.
   - Single active `<video>` decoder rule: gallery tiles are strictly static `<img>` thumbnails (`loading="lazy" decoding="async"`). Only one `<video>` element ever mounts at a time. On close/unmount/switch, explicitly run `video.pause(); video.removeAttribute('src'); video.load();`.
   - Zero base64 over Tauri IPC: all thumbnails & video streams flow over the authenticated loopback HTTP server (`http://127.0.0.1:<port>`) with `Accept-Ranges: bytes` and `206 Partial Content`.
   - Bounded LRU thumbnail cache with automatic eviction.

---

### Workspace Layout
All workspace runtime data lives in one `.mosaic/` directory. Only the agent guides stay at the root, where agents auto-discover them.

```text
<workspace>/
├── AGENTS.md
├── CLAUDE.md -> AGENTS.md
├── .agents/skills/media-curator/SKILL.md
├── .claude/skills/media-curator/SKILL.md
└── .mosaic/
    ├── temp_cache/       # Extracted frames, audio, MTP buffer, render scratch (auto-cleared)
    ├── selected_media/   # Verified copies of approved originals
    ├── output/           # Finished videos
    ├── selection.json    # SelectionFile
    ├── status.json       # StatusFile
    ├── settings.json     # Settings shared with agents, including autoApprove
    ├── manifest.json     # Workspace name and creation date
    ├── bridge.json       # BridgeInfo + workspacePath, mode 0600, removed on quit. Secret: never print the token
    └── state.lock        # flock shared by the app and media-bridge
```

- Rust resolves these paths only through the helpers in `workspace.rs` (`data_dir`, `temp_cache_dir`, `output_dir`, `selection_path`, ...).
- `.mosaic/` and its three folders must be real directories. The app and `media-bridge` refuse symlinks there, which could lead onto a device.
- The `notify` watcher covers `.mosaic/` only, so other activity in the workspace folder (such as a code repository) causes no work.
- Paths stored in JSON (`pulledLocalPath`) are relative to `<workspace>`. `relativePath` in `StorageEntry` is relative to its bucket folder.

---

## 2. Exact Shared JSON / TypeScript / Rust Contracts

All Rust structs use `#[serde(rename_all = "camelCase")]`.

### `BridgeInfo`
```json
{
  "baseUrl": "http://127.0.0.1:49218",
  "token": "hex-session-token",
  "port": 49218
}
```

### `DeviceInfo`
```json
{
  "id": "iphone:00008140-...",
  "name": "iPhone 16 Pro",
  "kind": "iphone" | "volume" | "android_adb" | "android_mtp" | "local_folder",
  "protocol": "AFC + ImageCaptureCore" | "AFC (USB)" | "macOS Volume" | "Linux Volume" | "Windows Volume" | "ADB" | "MTP (Plug & Play)" | "Local Folder",
  "status": "ready" | "locked" | "mtp_fallback" | "disconnected" | "error",
  "statusMessage": "Optional human message (e.g. Unlock iPhone & tap Trust This Computer)",
  "mountPath": "/Volumes/SANDISK_2TB, /media/user/SANDISK_2TB, E:\\ or /DCIM",
  "itemCount": 4218,
  "totalBytes": 73443940761,
  "readOnly": true
}
```

### `MediaItem`
```json
{
  "id": "stable-hash-id",
  "deviceId": "iphone:...",
  "relativePath": "DCIM/102APPLE/IMG_4821.MOV",
  "folderPath": "DCIM/102APPLE",
  "filename": "IMG_4821.MOV",
  "kind": "photo" | "video" | "audio" | "other",
  "ext": "mov",
  "mimeType": "video/quicktime",
  "sizeBytes": 333447168,
  "createdAt": "2026-12-24T17:42:10Z",
  "modifiedAt": "2026-12-24T17:42:10Z",
  "durationSec": 84.2,
  "width": 2160,
  "height": 3840,
  "fps": 60.0,
  "codec": "hevc",
  "orientation": "vertical" | "horizontal" | "square",
  "is4k": true,
  "thumbUrl": "http://127.0.0.1:PORT/thumb/...?token=...",
  "streamUrl": "http://127.0.0.1:PORT/media/...?token=..."
}
```

`MediaKind = "photo" | "video" | "audio" | "other"`, decided by the lowercase extension:

| Kind | Extensions | Metadata | `thumbUrl` |
| --- | --- | --- | --- |
| `photo` | jpg jpeg heic heif png webp gif bmp tif tiff dng cr2 cr3 nef arw orf rw2 raw avif svg | none in listings | set |
| `video` | mov mp4 m4v mkv avi webm mts m2ts 3gp ts wmv flv | `ffprobe`: all fields | set |
| `audio` | mp3 m4a wav aac flac ogg opus aiff aif alac wma caf amr mid midi | `ffprobe`: `durationSec` and `codec` only; cover art is not a video track | `""` |
| `other` | every other regular file, with or without an extension | never probed | `""` |

- The type table exists three times: `media_type` in `src-tauri/src/devices/mod.rs`, `scripts/iphone_afc_helper.py` and `scripts/media-bridge` (which must run without the others). `test_bridge.py` fails when they differ.
- Never listed or served: anything hidden (`.DS_Store`, `._*`, `.Spotlight-V100`, `.Trashes`, `.fseventsd`, `.TemporaryItems`, ...), `Thumbs.db`, `desktop.ini`, custom Finder icons and `.THM` camera sidecars. Drives also skip `$RECYCLE.BIN`, `System Volume Information`, `Backups.backupdb` and `node_modules`.
- "Every regular file" is within the folders Mosaic browses: all of a drive or local folder, `DCIM` on an iPhone, `DCIM` and `Movies` on Android.
- Unknown types, HTML and XML included, are served as `application/octet-stream`, and SVG with `Content-Security-Policy: sandbox`, so a file from a device can never run scripts on the token-bearing origin.

### `FolderNode`
```json
{
  "name": "102APPLE",
  "path": "DCIM/102APPLE",
  "itemCount": 1648,
  "totalBytes": 21474836480,
  "children": []
}
```

`itemCount` and `totalBytes` cover the folder's own files and every nested folder. On an iPhone the exact sizes need one `stat` per file, so the first tree of a large library takes as long as its first listing; the results are cached for 2 minutes and shared with `/media`.

### Workspace `.mosaic/selection.json` (`SelectionFile`)
```json
{
  "version": 1,
  "updatedAt": "2026-12-26T18:00:00Z",
  "updatedBy": "agent" | "user",
  "coveragePercent": 98.4,
  "skippedSegments": 0,
  "items": [
    {
      "mediaId": "stable-hash-id",
      "deviceId": "iphone:...",
      "relativePath": "DCIM/102APPLE/IMG_4821.MOV",
      "filename": "IMG_4821.MOV",
      "kind": "photo" | "video" | "audio" | "other",
      "durationSec": 84.2,
      "sizeBytes": 333447168,
      "status": "ai_pick" | "approved" | "added_by_user" | "removed_by_user",
      "role": "01 · Hook",
      "reason": "Clean backlit golden-hour wave crest with steady horizon.",
      "userNote": "Trim 0.5s off start",
      "order": 1,
      "highlights": [
        { "startSec": 13.0, "endSec": 25.0, "label": "Wave crash" }
      ],
      "pulledLocalPath": ".mosaic/selected_media/IMG_4821.MOV",
      "sha256": "..."
    }
  ]
}
```

### Workspace `.mosaic/status.json` (`StatusFile`)
Scan coverage tracks extraction for the declared scope. A new `set-status --state analyzing --new-scan
--total N` resets previous coverage and counters. Resuming and reinspecting use the same scan.

```json
{
  "state": "idle" | "analyzing" | "pulling" | "rendering" | "cleaning" | "completed" | "error",
  "agentName": "Codex / Claude Code",
  "phase": "Pass 2/2 — Deep Visual & Audio Inspection",
  "message": "Synced with workspace",
  "currentClip": "IMG_4821.MOV",
  "processedClips": 34,
  "totalClips": 42,
  "progressPercent": 81,
  "coveragePercent": 98.4,
  "skippedSegments": 0,
  "tempCacheBytes": 0,
  "tempClearedAt": "2026-12-26T18:05:00Z",
  "updatedAt": "2026-12-26T18:05:00Z",
  "coverage": [
    {
      "deviceId": "iphone:...",
      "relativePath": "DCIM/102APPLE/IMG_4821.MOV",
      "filename": "IMG_4821.MOV",
      "durationSec": 84.2,
      "percentScanned": 100,
      "keyframes": true,
      "audioWav": true,
      "reinspectedRanges": ["00:13-00:25"]
    }
  ],
  "recentLogs": [
    { "time": "18:02:11", "command": "extract-frames --id IMG_4821 --range 13-25" }
  ]
}
```

### `StorageInventory` (Powers the `Storage` Sidebar Tab & Synced Footer)
```json
{
  "workspacePath": "/Users/.../Mosaic/workspace",
  "totalLocalBytes": 1950000000,
  "thumbnailCache": {
    "path": "/Users/.../Library/Caches/com.mosaic.desktop/thumbs",
    "bytes": 35861299,
    "capBytes": 157286400,
    "itemCount": 1240
  },
  "tempCache": {
    "path": ".../.mosaic/temp_cache",
    "bytes": 1524713390,
    "itemCount": 86,
    "entries": [
      { "name": "frames", "relativePath": "frames", "bytes": 1027604480, "kind": "dir", "category": "frames", "modifiedAt": "..." }
    ]
  },
  "selectedMedia": {
    "path": ".../.mosaic/selected_media",
    "bytes": 1975684956,
    "itemCount": 12,
    "entries": [
      { "name": "IMG_4821.MOV", "relativePath": "IMG_4821.MOV", "bytes": 333447168, "kind": "file", "category": "selected", "modifiedAt": "...", "streamUrl": "..." }
    ]
  },
  "outputs": {
    "path": ".../.mosaic/output",
    "bytes": 1254100000,
    "itemCount": 3,
    "entries": [
      { "name": "Goa_Sunset_Reel_v2_9x16.mp4", "relativePath": "Goa_Sunset_Reel_v2_9x16.mp4", "bytes": 50541363, "kind": "file", "category": "output", "modifiedAt": "...", "streamUrl": "..." }
    ]
  },
  "stateFilesBytes": 24576,
  "lastCleanedAt": "2026-12-26T18:10:00Z"
}
```

### `OutputFile`
```json
{
  "name": "Goa_Sunset_Reel_v2_9x16.mp4",
  "path": "/abs/path/.mosaic/output/Goa_Sunset_Reel_v2_9x16.mp4",
  "sizeBytes": 50541363,
  "durationSec": 34.0,
  "width": 1080,
  "height": 1920,
  "fps": 60.0,
  "codec": "h264",
  "aspect": "9:16" | "16:9" | "other",
  "modifiedAt": "2026-12-26T18:10:00Z",
  "streamUrl": "http://127.0.0.1:PORT/local/file?..."
}
```

### `HealthReport`
```json
{
  "checkedAt": "2026-12-26T18:00:00Z",
  "requiredReady": 5,
  "requiredTotal": 5,
  "overallReady": 6,
  "overallTotal": 7,
  "systemSummary": {
    "arch": "arm64",
    "os": "macos" | "linux" | "windows",
    "osVersion": "macOS 27.0.1",
    "mode": "desktop" | "headless",
    "ramMb": 24.0,
    "bridgeUrl": "http://127.0.0.1:49218",
    "bridgeLatencyMs": 0.4,
    "workspaceFilesReady": true
  },
  "checks": [
    {
      "id": "ffmpeg" | "pymobiledevice3" | "iccore" | "adb" | "libmtp" | "volumes" | "bridge" | "usbmuxd" | "photo_tools" | "editing_tools",
      "name": "FFmpeg & FFprobe",
      "detail": "v9.0.2 · /opt/homebrew/bin/ffmpeg",
      "subtext": "Hardware VideoToolbox HEVC Active",
      "required": true,
      "status": "ready" | "optional_missing" | "action_needed",
      "installCommand": "brew install libmtp",
      "path": "/opt/homebrew/bin/ffmpeg"
    }
  ]
}
```

`systemSummary.ramMb` is the resident memory (RSS) of the Mosaic process in MB, rounded to 1 decimal place (`24.0` if it cannot be read). On macOS, WebKit renders the window in separate processes that are not included.

`os` and `mode` are optional for the UI. It takes shortcuts (`⌘` or `Ctrl`), the file manager name and the titlebar inset from `os`, and falls back to `navigator.platform` until the first health report arrives (`src/lib/platform.ts`). `arm64` is labelled Apple Silicon only on macOS. `installCommand` always matches the running system.

### `AppSettings`
```json
{
  "theme": "dark-pure" | "dark-carbon" | "light-pure" | "light-paper",
  "matchSystemAppearance": false,
  "alwaysShowDurations": true,
  "thumbnailCacheCapMb": 150,
  "autoClearTempAfterRender": true,
  "autoClearTempOnQuit": true,
  "tempWarningGb": 2.0,
  "defaultWorkspaceDir": "/path/to/the/T3 Code project",
  "autoApprove": true
}
```

- `defaultWorkspaceDir` is the T3 Code project folder itself, with `.mosaic/` directly inside it. The UI opens it with **Open Project Workspace**.
- `autoApprove` defaults to `true`.
  - `true`: `media-bridge write-selection` saves new proposals as `approved`. The agent continues with `pull-approved`, the render and `clean-temp` without a manual review.
  - `false`: proposals stay `ai_pick`. The agent cleans up, stops, and waits for the user to approve in **AI Picks**.
  - `removed_by_user` always survives, in both modes. The setting never allows a write to a device.
  - Only the user decides. An agent changes it only when the user explicitly asks.
- `<workspace>/.mosaic/settings.json` is how agents and the app share the setting. `media-bridge settings --workspace . [--auto-approve on|off]` reads and writes it with or without Mosaic running. A change made while Mosaic is running reaches the UI through `settings:updated`.
- React keeps unsaved changes on top of any `settings:updated` payload, so an agent's change cannot undo a switch the user has just flipped.

---

## 3. Exact Tauri Commands (`invoke`)
1. `get_bridge_info() -> BridgeInfo`
2. `get_settings() -> AppSettings`
3. `update_settings(settings: AppSettings) -> AppSettings`
4. `list_recent_workspaces() -> Vec<WorkspaceSummary>`
5. `open_or_create_workspace(path: String) -> WorkspaceInfo` (bootstraps `AGENTS.md`, `CLAUDE.md` symlink, `.agents/skills/media-curator/SKILL.md`, `.claude/skills/media-curator/SKILL.md` and `.mosaic/` with `manifest.json`, `selection.json`, `status.json`, `temp_cache/`, `selected_media/`, `output/`, writes `.mosaic/bridge.json`, starts the `notify` file watcher on `.mosaic/`)
6. `get_active_workspace() -> Option<WorkspaceInfo>`
7. `list_devices() -> Vec<DeviceInfo>`
8. `add_local_folder_device(path: String) -> DeviceInfo` (read-only mount of any local folder for testing/editing alongside USB)
9. `list_device_media(device_id: String, folder_path: Option<String>) -> Vec<MediaItem>`
10. `list_device_folders(device_id: String) -> Vec<FolderNode>`
11. `get_selection() -> SelectionFile`
12. `save_selection(selection: SelectionFile) -> SelectionFile`
13. `get_agent_status() -> StatusFile`
14. `pull_approved_media(media_ids: Option<Vec<String>>) -> PullResult` (selective read-only copy of approved picks into `.mosaic/selected_media/` with SHA-256 verification)
15. `list_outputs() -> Vec<OutputFile>`
16. `get_storage_inventory() -> StorageInventory`
17. `clear_storage_bucket(bucket: String) -> StorageInventory` (`"thumbnail_cache" | "temp_cache" | "selected_media" | "outputs" | "all_local"`)
18. `delete_storage_entry(bucket: String, relative_path: String) -> StorageInventory` (deletes a single local file/dir inside `.mosaic/temp_cache`, `.mosaic/selected_media`, or `.mosaic/output` — strictly refuses path traversal and NEVER touches USB!)
19. `run_health_check() -> HealthReport`
20. `reveal_in_finder(path: String) -> ()` (Finder, Explorer or the Linux file manager; the name is historical)
21. `approve_pending(media_ids: HashSet<String>) -> (SelectionFile, usize)` is a native UI command only.
    **Approve All** submits the pending IDs displayed when clicked. The backend rechecks `ai_pick` under
    the workspace lock, saves once, and returns the current selection and number changed. A change emits
    `selection:updated`. Pulling originals remains a separate operation.

## 4. Exact Tauri Events Emitted by Rust -> React
- `devices:updated` (`Vec<DeviceInfo>`)
- `media:updated` (`{ "deviceId": "iphone:..." }`) — background `ffprobe` finished for a device after `list_device_media` had already returned. React silently re-lists the media when it is the active device (`loadingMedia` stays `false`, the list on screen is kept). Listing again also starts the next batch of up to 500 clips, so a large library fills in while it stays open.
- `selection:updated` (`SelectionFile`)
- `status:updated` (`StatusFile`)
- `outputs:updated` (`Vec<OutputFile>`)
- `storage:updated` (`StorageInventory`)
- `settings:updated` (`AppSettings`): settings changed in the app, through `POST /api/settings`, or in `.mosaic/settings.json`. React applies them at once

## 5. Loopback HTTP Server (`127.0.0.1:<port>`, `token` via `?token=` or `Authorization: Bearer`)
- `GET /health` → `{ ok: true, workspace, bridgePort, mode, pid, os, autoApprove }`. Needs no token. `workspace` is `null` when none is open. `mode` is `"desktop"` or `"headless"`, so `media-bridge headless status` can tell which one is running
- `GET /api/settings` → `AppSettings`
- `POST /api/settings` → merges the given fields into the settings, returns `AppSettings` and emits `settings:updated`
- `POST /api/shutdown` → `{ ok: true, stopping: true }` and stops a headless instance cleanly. Used by `media-bridge headless stop`. The desktop app keeps running and answers `409` with `error: "desktop_mode"`
- `GET /api/devices` → `Vec<DeviceInfo>`
- `GET /api/devices/:device_id/media?folder=...` → `Vec<MediaItem>`
- `GET /api/devices/:device_id/folders` → `Vec<FolderNode>`
- `GET /media/:device_id/*path` → True byte-range stream (`200` / `206 Partial Content`, `Accept-Ranges: bytes`, `Content-Range`, `Content-Type`) directly from USB/iPhone AFC/ADB without copying, for all four kinds of file!
- `GET /thumb/:device_id/*path` → JPEG thumbnail backed by bounded LRU cache (`cache.rs`). `404` for `audio` and `other`, without starting ffmpeg
- `GET /local/file?bucket=selected_media|output|temp_cache&path=...` → Safe sandboxed `206 Partial Content` local file stream from `<workspace>/.mosaic/<bucket>/`
- `POST /api/pull-approved` → Pulls approved items from USB into `.mosaic/selected_media/`
- `POST /api/clean-temp` → Wipes `.mosaic/temp_cache/` and updates `.mosaic/status.json` + emits `storage:updated`

## 6. iPhone AFC Read-Only Bridge (`scripts/iphone_afc_helper.py`)
Runs under `~/.local/share/uv/tools/pymobiledevice3/bin/python` (resolved dynamically via `which pymobiledevice3` shebang, with fallback).
- Uses `pymobiledevice3==11.84.0` async API:
  - `await usbmux.list_devices()`
  - `lockdown = await create_using_usbmux(serial=udid, autopair=False)` (gracefully reports `status: "locked"` on `PairingError` / `PasswordRequiredError` / `UserDeniedPairingError` / `InvalidHostIDError`)
  - `afc = AfcService(lockdown); await afc.connect()`
  - **STRICTLY READ-ONLY:** Uses ONLY `listdir`, `stat`, `fopen(path, "r")`, `pread(handle, size, offset)`, `fclose(handle)`. ZERO write/unlink/rename methods exist in the script!
- Supports both:
  1. **Persistent local HTTP daemon mode** (`--serve --port <p> --token <t>`) kept alive by Rust so `AfcService` sessions stay warm per UDID and serve `/devices`, `/folders`, `/media`, `/stream` (`206 Partial Content` via `pread`!), `/thumb` (FFmpeg/sips thumbnail from small prefix or EXIF; `404` for `audio` and `other`), `/probe` (`ffprobe` over HTTP Range for video and audio; `415` for `other`), and `/pull` (streaming copy + SHA-256) with sub-50ms latency!
  2. **Standalone CLI subcommands** (`devices`, `folders`, `media`, `pull`) for direct CLI verification & `media-bridge` fallback!

## 7. Platforms

| Layer | macOS | Linux | Windows |
| --- | --- | --- | --- |
| Drives and cards | `/Volumes/*`, `macOS Volume` | `/media/*`, `/run/media/*`, `/mnt/*`, `Linux Volume` | removable and external drive letters, `Windows Volume` |
| iPhone | AFC, with the ImageCaptureCore probe: `AFC + ImageCaptureCore` | AFC through `usbmuxd`: `AFC (USB)` | AFC through Apple's USB driver: `AFC (USB)` |
| Android | ADB, then `libmtp` | ADB, then `libmtp` | ADB |
| Photo conversion | `sips` | ImageMagick, `heif-convert` or Pillow with `pillow-heif` | ImageMagick or Pillow with `pillow-heif` |
| Titlebar | overlay with traffic lights, inset content | system window frame, no inset | system window frame, no inset |
| Shortcuts | `⌘` | `Ctrl` | `Ctrl` |

- Read-only access is the same everywhere. That includes desktop mounts of phones, such as `/run/user/*/gvfs/*`.
- `helpers/iccore/` is built and used on macOS only.
- `media-bridge check-tools` detects the system and reports FFmpeg and FFprobe with the filters `drawtext`, `subtitles`, `tonemap`, `loudnorm` and `silencedetect`; `python3`, `uv`, `pymobiledevice3`, `usbmuxd` (Linux), `adb` and `libmtp`; photo converters; `whisper-cli` and `sox`; and fonts. Each missing tool comes with an install command for that system. The command only reports. Installing is up to the agent or the user.
- Agents run `check-tools` before scanning or editing and install only what the task needs.

## 8. Headless Mode and the Single-Instance Rule

Headless mode runs the backend (devices, loopback server, workspace, watcher) without a window or web view.

- Start it with `media-bridge headless start --workspace <path>`, with the `mosaic-headless` binary, or with `mosaic --headless`. `mosaic-headless` builds with `--no-default-features`, so a server needs no WebKit.
- **One instance per user, in either mode.** The running instance holds an exclusive lock on `instance.lock` and describes itself in `instance.json`. A second desktop or headless start fails while the lock is held. The system releases the lock if the process dies, so a stale `instance.json` never blocks a start.
- `media-bridge headless status` reports whether Mosaic is running and in which mode. `media-bridge headless stop` ends a headless instance through `POST /api/shutdown`. It does not close the desktop app.
- Both files are in Mosaic's settings folder `com.mosaic.desktop`, next to `config.json`: under `~/Library/Application Support` on macOS, `$XDG_CONFIG_HOME` or `~/.config` on Linux, and `%APPDATA%` on Windows.
- `instance.json` is `{ pid, mode, workspace, baseUrl, port, startedAt }` with mode `0600`. `workspace`, `baseUrl` and `port` are `null` while Mosaic starts. It never holds the session token. Mosaic removes it on exit and leaves `instance.lock` in place.
- `.mosaic/bridge.json` has the same format and the same `0600` rule in both modes: `{ baseUrl, token, port, workspacePath, mode, pid }`. Mosaic removes it on exit.
- An agent that started headless mode asks the user at the end whether to close it or keep it running. It never stops an instance it did not start.
