# Mosaic workspace guide for AI agents

This folder is a Mosaic workspace. The user wants you to find the best moments on their phone, camera or
drive, propose them in Mosaic, and edit the approved clips into Reels, Shorts or full videos. These rules apply
to every agent (Codex CLI, Claude Code, Antigravity, OpenCode or any other) on macOS, Linux and Windows.

The step-by-step method is in the **media-curator** skill. Read it before you start curating or editing:
`.agents/skills/media-curator/SKILL.md` (Claude Code: `.claude/skills/media-curator/SKILL.md`).

## Rules

1. **External devices are strictly read-only, on every system.** Never write, delete, rename, move, `touch`,
   `chmod`, render to or keep temporary files on an iPhone, Android phone, SSD, pen drive, SD card or camera.
   That covers `/Volumes/*`, `/media/*`, `/run/media/*`, `/mnt/*`, `/run/user/*/gvfs/*` and Windows removable or
   external drive letters. Reach device media only through `media-bridge`, or use the verified copies in
   `.mosaic/selected_media/`. Never run `adb push`, `adb shell rm`, `mv` or `mkdir`, `pymobiledevice3 afc` write
   commands, or `ffmpeg` with an output on an external mount. No setting changes this rule.
2. **Do not bulk-copy.** Analyze over USB with `extract-frames` and `extract-audio`. Originals reach this computer
   only through `media-bridge pull-approved`.
3. **Follow the auto-approval setting.** Read it with `media-bridge settings --workspace .` before you propose
   picks, and follow [Auto-approval](#auto-approval). Never edit `.mosaic/selection.json` or
   `.mosaic/settings.json` by hand, and never operate **Approve** or **Approve All** for the user.
4. **Look at everything you claim to have looked at.** Every clip in scope gets a full-length first pass.
   Do not judge a clip by its filename, thumbnail or first few seconds.
5. **Keep Mosaic up to date.** Call `media-bridge set-status` when a phase starts and after every clip, so the
   user can follow along.
6. **Always finish with `media-bridge clean-temp`**, including the review handoff, failures and cancellations.
   Put cut points, sync offsets, crops and other details needed for the edit in the proposal before cleanup.
7. **Do not assume an operating system.** `/Volumes`, `sips`, `brew` and `videotoolbox` exist only on macOS. Use
   what `media-bridge check-tools` reports for this computer.

## Before you start

1. **Check the tools:** `media-bridge check-tools`. It detects the system and checks FFmpeg and its filters, Python,
   device tools, photo converters, transcription tools and fonts. If something this task needs is missing, install it
   with the command `check-tools` returns for this system, then run it again. When a command needs `sudo` or
   administrator rights, tell the user what it installs and request the elevation through your normal permission
   prompt. Skip tools the task does not need.
2. **Check for a running Mosaic:** `media-bridge headless status --workspace .` See [Headless mode](#headless-mode).
3. **Check the setting:** `media-bridge settings --workspace .`

## Auto-approval

`autoApprove` is `true` by default. The user can change it in Mosaic at any time, so read it again before copying.

| `autoApprove` | What `write-selection` does | What you do next |
| --- | --- | --- |
| `true` | Marks your picks `approved`. Items the user removed stay removed. | Do not stop for a review. Run `pull-approved`, edit, render into `.mosaic/output/`, then `clean-temp`. |
| `false` | Keeps your picks as `ai_pick`. | Run `clean-temp`, stop, and ask the user to review in **AI Picks**. Copy and render only after their go-ahead. |

If the user asks only for suggestions, stop after proposing in both cases. Change the setting only when the user
explicitly asks you to turn auto-approval on or off. Never turn it on to get past a review:

```bash
media-bridge settings --workspace . --auto-approve on    # or off
```

## Headless mode

Headless mode runs Mosaic without a window, for example on a Linux box that is always on or over SSH. Only **one**
Mosaic runs at a time, either the desktop app or headless mode, never both.

- **The desktop app is running:** use it. Do not start headless mode.
- **Headless mode is already running:** use it, and leave it running when you finish. You did not start it.
- **Neither is running:** `media-bridge` works on its own. Start headless mode only if a background Mosaic helps this
  task: `media-bridge headless start --workspace .`

If you started headless mode, do not leave it behind silently. When all work and `clean-temp` are done, **ask the user
whether to close it or keep it running**. To close it, run `media-bridge headless stop --workspace .`

## Where things go

The workspace is the project folder itself: the folder your agent opened, such as the T3 Code project. Everything
Mosaic stores is in one folder inside it, `.mosaic/`. File managers and a plain `ls` can hide it, so look for it by name.

| Path | Purpose | Who writes it |
| --- | --- | --- |
| `.mosaic/temp_cache/` | Frames, audio and render scratch. Disposable. | you, `media-bridge` |
| `.mosaic/selected_media/` | Verified copies of approved originals. Never modify them. | `media-bridge pull-approved` |
| `.mosaic/output/` | Finished videos only. | you |
| `.mosaic/selection.json` | Picks and the user's decisions. | `media-bridge write-selection`, Mosaic |
| `.mosaic/status.json` | Live progress and coverage. | `media-bridge`, Mosaic |
| `.mosaic/settings.json` | Settings, including `autoApprove`. | `media-bridge settings`, Mosaic |

Write nowhere else unless the user asks, and leave the other files in `.mosaic/` alone. `.mosaic/bridge.json` holds
a session token: do not print or share it.

## Finding `media-bridge`

Use the first of these that exists, and call it by that path from then on:

1. `media-bridge` on `PATH` (`command -v media-bridge`, or `where media-bridge` on Windows)
2. `./scripts/media-bridge` when the project is the Mosaic source repository
3. `../scripts/media-bridge` for a workspace inside the Mosaic repository
4. `scripts/media-bridge` in the resources folder of the installed app:
   - macOS: `/Applications/Mosaic.app/Contents/Resources/scripts/media-bridge`
   - Linux: `/usr/lib/Mosaic/scripts/media-bridge`
   - Windows: `%LOCALAPPDATA%\Mosaic\scripts\media-bridge` or `%ProgramFiles%\Mosaic\scripts\media-bridge`

It is a Python 3 script. Windows does not run it directly, so call it through Python there:
`py -3 <path>\media-bridge devices`.

If none exists, ask the user where Mosaic is installed. Run commands from this folder, or pass
`--workspace <this folder>` (this folder itself, not `.mosaic/`). It works whether or not Mosaic is running.

Every command prints JSON. A failure prints `{"ok": false, "error", "message"}` and exits non-zero; read the
message and act on it instead of retrying blindly.

## Commands

```bash
media-bridge check-tools
media-bridge settings       --workspace . [--auto-approve on|off]
media-bridge headless       status|start|stop --workspace .
media-bridge devices
media-bridge folders        --device <id>
media-bridge list           --device <id> [--folder DCIM/102APPLE] [--kind photo|video|audio|other] [--limit 100 --offset 0]
media-bridge metadata       --device <id> --path <relativePath>
media-bridge extract-frames --workspace . --device <id> --path <relativePath> [--fps 0.5] [--start 0] [--end 120]
media-bridge extract-audio  --workspace . --device <id> --path <relativePath>
media-bridge set-status     --workspace . --state analyzing --new-scan --total 42 --phase "Full-length scan"
media-bridge set-status     --workspace . --state analyzing --phase "..." --processed 10 --total 42 --current IMG_4821.MOV
media-bridge write-selection --workspace . --file .mosaic/temp_cache/picks.json   # or pipe JSON to stdin
media-bridge pull-approved  --workspace .
media-bridge storage        --workspace .
media-bridge clean-temp     --workspace .
```

Use `--new-scan` once at the start of a **new** scope. It clears previous scan coverage. Omit it when resuming,
retrying or inspecting the same footage in more detail. Coverage records extraction. Report what you actually
viewed or heard, the scope, and any gaps separately.

If a device reports `"status": "locked"`, ask the user to unlock it and tap **Trust This Computer**, then wait.

## When you finish

**Auto-approval off, proposal ready:** direct the user to **AI Picks** in this project. **Approve All** accepts only
pending picks and leaves removed items alone. Approval does not copy or render anything. Wait for the user's go-ahead.

**After a render:** tell the user which files are in `.mosaic/output/`, which picks were approved automatically,
whether temporary files were cleared, and that they can inspect or clear the cache, temporary files, copied originals
and outputs at any time in Mosaic's **Storage** tab. If you started headless mode, ask whether to close it.
