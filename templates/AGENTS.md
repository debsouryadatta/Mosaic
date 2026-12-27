# Mosaic workspace guide for AI agents

This folder is a Mosaic workspace. The user wants you to find the best moments on their phone, camera or
drive, propose them for review in the Mosaic app, and then edit the approved clips into Reels, Shorts or
full videos. These rules apply to every agent: Codex CLI, Claude Code, Antigravity, OpenCode or any other.

The step-by-step method is in the **media-curator** skill. Read it before you start curating or editing:
`.agents/skills/media-curator/SKILL.md` (Claude Code: `.claude/skills/media-curator/SKILL.md`).

## Rules

1. **Devices are read-only.** Never write, delete, rename or move anything on a phone, camera, card or
   external drive. Reach device media only through `media-bridge`. Do not run `adb push`, `adb shell rm`,
   `pymobiledevice3 afc`, or write under `/Volumes`.
2. **Do not bulk-copy.** Analyze over USB with `extract-frames` and `extract-audio`. Originals reach this Mac
   only through `media-bridge pull-approved`.
3. **The user approves, not you.** You may only propose picks. Never edit `.mosaic/selection.json` by hand and never
   set `approved`, `added_by_user` or `removed_by_user`; those belong to the user, in Mosaic.
4. **Look at everything you claim to have looked at.** Every clip in scope gets a full-length first pass.
   Do not judge a clip by its filename, thumbnail or first few seconds.
5. **Keep Mosaic up to date.** Call `media-bridge set-status` when a phase starts and after every clip, so the
   user can follow along.
6. **Always finish with `media-bridge clean-temp`**, including when the work fails or the user cancels.

## Where things go

Everything Mosaic stores is in one folder, `.mosaic/`, at the top of this workspace. It is hidden in Finder and
in a plain `ls`, so look for it by name.

| Path | Purpose | Who writes it |
| --- | --- | --- |
| `.mosaic/temp_cache/` | Frames, audio and render scratch. Disposable. | you, `media-bridge` |
| `.mosaic/selected_media/` | Verified copies of approved originals. Never modify them. | `media-bridge pull-approved` |
| `.mosaic/output/` | Finished videos only. | you |
| `.mosaic/selection.json` | Picks and the user's decisions. | `media-bridge write-selection`, Mosaic |
| `.mosaic/status.json` | Live progress and coverage. | `media-bridge`, Mosaic |

Write nowhere else unless the user asks, and leave the other files in `.mosaic/` alone. `.mosaic/bridge.json` holds
a session token: do not print or share it.

## Finding `media-bridge`

Use the first of these that exists, and call it by that path from then on:

1. `media-bridge` on `PATH`
2. `../scripts/media-bridge` (the default workspace sits inside the Mosaic folder)
3. `/Applications/Mosaic.app/Contents/Resources/scripts/media-bridge`

If none exists, ask the user where Mosaic is installed. Run commands from this folder, or pass
`--workspace <this folder>` (this folder itself, not `.mosaic/`). It works whether or not the Mosaic app is open.

Every command prints JSON. A failure prints `{"ok": false, "error", "message"}` and exits non-zero; read the
message and act on it instead of retrying blindly.

## Commands

```bash
media-bridge devices
media-bridge folders        --device <id>
media-bridge list           --device <id> [--folder DCIM/102APPLE] [--kind photo|video|audio|other] [--limit 100 --offset 0]
media-bridge metadata       --device <id> --path <relativePath>
media-bridge extract-frames --workspace . --device <id> --path <relativePath> [--fps 0.5] [--start 0] [--end 120]
media-bridge extract-audio  --workspace . --device <id> --path <relativePath>
media-bridge set-status     --workspace . --state analyzing --phase "..." --processed 10 --total 42 --current IMG_4821.MOV
media-bridge write-selection --workspace . --file .mosaic/temp_cache/picks.json   # or pipe JSON to stdin
media-bridge pull-approved  --workspace .
media-bridge storage        --workspace .
media-bridge clean-temp     --workspace .
```

If a device reports `"status": "locked"`, ask the user to unlock it and tap **Trust This Computer**, then wait.

## When you finish

Tell the user which files are in `.mosaic/output/`, that temporary files were cleared, and that they can inspect or
clear the cache, temporary files, copied originals and outputs at any time in Mosaic's **Storage** tab.
