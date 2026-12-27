---
name: media-curator
description: Find the best moments in photos and videos on a connected iPhone, Android phone, camera card or drive, propose them in Mosaic, and edit approved clips into Reels, Shorts or full videos on macOS, Linux or Windows. Use when the user asks to pick, review, shortlist or analyze footage from a device, or to make a video from it, inside a Mosaic workspace.
---

# Media curator

Work through the steps in order. Steps 0 to 4 end with a proposal. What happens next depends on the user's
auto-approval setting: when it is on, continue straight to steps 5 to 7; when it is off, stop until the user approves
picks in Mosaic. The rules in `AGENTS.md` always apply: external devices are strictly read-only, the setting belongs to
the user, and temporary files are cleaned at the end. `AGENTS.md` also explains how to locate `media-bridge`.

## 0. Check this computer

Do this before scanning or editing, above all on a computer you have not used before.

```bash
media-bridge check-tools
media-bridge headless status --workspace .
media-bridge settings --workspace .
```

**Tools.** `check-tools` detects the system (macOS, Linux or Windows) and reports what is installed:

| Needed for | Tools |
| --- | --- |
| All scanning and editing | `ffmpeg` and `ffprobe`, `python3` |
| iPhone | `uv`, `pymobiledevice3`, and `usbmuxd` on Linux |
| Android | `adb`, or `libmtp` when USB debugging is off |
| Titles, subtitles, HDR and sound | the FFmpeg filters `drawtext`, `subtitles`, `tonemap`, `loudnorm` and `silencedetect`; fonts (`fc-list`) |
| HEIC and other photos | one of `sips` (macOS), `magick` or `convert`, `heif-convert`, Pillow with `pillow-heif` |
| Speech and audio cleanup | `whisper-cli`, `sox` |

Work out what the user's request needs, then install whatever is missing with the command `check-tools` returns for
this system. Package names and package managers differ, so do not guess or reuse a macOS command elsewhere. If a
command needs `sudo` or administrator rights, tell the user what it installs and request the elevation through your
normal permission prompt. Run `check-tools` again and continue only when the required tools are ready. If the user
declines, say what will not work and use an alternative if one exists.

**Running Mosaic.** Only one Mosaic runs at a time. If the desktop app is running, use it and do not start headless
mode. If nothing is running and a background Mosaic helps, for example on a server or over SSH, run
`media-bridge headless start --workspace .` and remember that you started it. Step 7 covers closing it.

**Auto-approval.** Note whether `autoApprove` is `true` (the default) or `false`. It decides what happens after step 4.
Change it only when the user explicitly asks.

## 1. Agree on scope

```bash
media-bridge devices
media-bridge folders --device <id>
media-bridge list --device <id> --folder DCIM/102APPLE --kind video --limit 100
```

Settle three things: which folders or dates to look at, what to make (Reel or Short 9:16, full video 16:9), and
roughly how long. Ask only for what the request leaves open. If the user requests the whole device, keep that
scope. Page through every result with `--offset` or use `--limit 0` for all items. Include `--kind audio` when
looking for separate recordings. Use `metadata` for duration, resolution, fps and orientation.

```bash
media-bridge set-status --workspace . --agent "<your name>" --state analyzing --new-scan \
  --phase "Pass 1/2: Full-length scan" --processed 0 --total <clips in scope>
```

Include every in-scope video, audio recording and photo in `--total`. Use `--new-scan` only when starting a new
scope. Omit it on resume and during Pass 2. Track each file by device and relative path, since names can repeat.

## 2. Pass 1: scan every clip from start to end

For **each video** in scope, use both extractions. For a photo use only frames. For an audio file use only
audio. Update progress after every item, including failures.

```bash
media-bridge extract-frames --workspace . --device <id> --path <relativePath> --fps 0.5
media-bridge extract-audio  --workspace . --device <id> --path <relativePath>
media-bridge set-status --workspace . --state analyzing --processed <n> --total <total> --current <filename>
```

- Look at **all** the frames. Extracting them marks the range as scanned, so an image you skip becomes a false
  claim to the user. Contact sheets make this quick:

  ```bash
  mkdir -p .mosaic/temp_cache/sheets
  ffmpeg -v error -pattern_type glob -i '.mosaic/temp_cache/frames/IMG_4821/*.jpg' \
    -vf "scale=320:-2,tile=4x4" .mosaic/temp_cache/sheets/IMG_4821_%02d.jpg
  ```

  Windows builds of FFmpeg have no `glob`. List the frames in a text file there, one `file '<path>'` per line, and
  read it with `-f concat -safe 0 -i`. Create folders and move files with your shell's own commands.

  Take the folder from `framesDir` in the command's output; clips that share a name get separate folders. Each
  filename ends with its exact time: `IMG_4821_t00014.000.jpg` is 14.0 seconds in.
- Split long videos with `--start` and `--end`. Coverage adds the ranges together. If a short clip returns
  no frames, check the duration and try a denser sample such as `--fps 4`.
- `unscannedRanges` must be empty before you move on. If a command reports `incomplete_extraction`, run it again
  for the missing range.
- Use the audio. Transcribe speech if a local tool such as `whisper-cli` is available, and find quiet and loud
  parts with `ffmpeg -i <wav> -af silencedetect=n=-35dB:d=0.6,ebur128 -f null -`. A laugh, a reaction or a
  clean sentence is often the reason to keep a clip. `"hasAudio": false` just means the clip is silent.
- Photos work with `extract-frames` too. It converts HEIC and DNG to a JPEG you can open.
- Write down candidate moments as you go, with start and end times. `.mosaic/temp_cache/` can be emptied between clips
  if space runs low (`media-bridge storage --workspace .`); coverage is kept.

**Check coverage before Pass 2.** Compare the scope list to the device and path entries in `.mosaic/status.json`.
Target `coveragePercent` of 100 and `skippedSegments` of 0. These measure extraction. Check the actual frames and
audio before reporting review. Describe the sampling rate, missing files and any unreviewed ranges honestly.

## 3. Pass 2: inspect promising moments closely

```bash
media-bridge set-status --workspace . --state analyzing --phase "Pass 2/2: Close inspection"
media-bridge extract-frames --workspace . --device <id> --path <relativePath> --fps 2 --start 13 --end 25
```

Start about two seconds before each moment and end two seconds after. Then check:

- **Technical:** focus, shake, exposure, blocked lens, a horizon that is noticeably off.
- **Content:** a clear subject, eyes open, the peak of the action, an expression worth keeping.
- **Cut points:** the first and last frame where the clip can start and end cleanly, and whether a sentence would
  be cut off.
- **Fit:** whether the subject survives a 9:16 crop. Drop near-duplicates and keep the best take.

## 4. Propose picks

Write the picks to `.mosaic/temp_cache/picks.json`, copying `id` (as `mediaId`), `deviceId`, `relativePath`, `sizeBytes`
and `durationSec` from `list` and `metadata`:

```json
{
  "items": [
    {
      "mediaId": "<id from list>",
      "deviceId": "iphone:00008140-...",
      "relativePath": "DCIM/102APPLE/IMG_4821.MOV",
      "sizeBytes": 333447168,
      "durationSec": 84.2,
      "role": "01 · Hook",
      "reason": "Backlit wave breaks at 0:14 with a level horizon; strong natural sound.",
      "order": 1,
      "highlights": [{ "startSec": 13.0, "endSec": 25.0, "label": "Wave crash" }]
    }
  ]
}
```

```bash
media-bridge write-selection --workspace . --file .mosaic/temp_cache/picks.json
```

- `reason` should say what is in the shot and why it earns its place, so the user can judge it without you.
- `role` places it in the story: Hook, Build, Detail, Peak, Ending.
- With `autoApprove` on, the picks are saved as `approved`. With it off, they are saved as `ai_pick`. Items the user
  removed stay removed either way. Propose only clips you would defend, since nobody may check them before the render.
- Send the complete list each time. Your earlier proposals are replaced, but anything the user approved, added or
  removed keeps its status. Picks with user notes survive as well.
- Record any crop, freeze duration, audio replacement and sync offsets in the reason. Check the planned
  runtime on the edit timeline. Overlapping sound and picture do not add to the duration twice.
- Read the returned counts and warnings. Check that the intended picks are present and the project path
  matches Mosaic.

Read `media-bridge settings --workspace .` again, because the user may have changed it while you were scanning.

**Auto-approval is on: keep going.** Do not stop or ask for a manual review. Continue with step 5. The exception is a
user who asked only for suggestions: hand over the proposal as described below.

**Auto-approval is off: stop for review.** Clean up and hand over:

```bash
media-bridge clean-temp --workspace .
media-bridge set-status --workspace . --state idle --phase "Waiting for your review" --message "12 picks ready to review in Mosaic"
```

Tell the user to open **AI Picks** (⌘2 on macOS, Ctrl+2 on Linux and Windows) in this project. They can use
**Approve** on one pick or **Approve All** from **All** or **Needs Review**. Removed items stay removed. Only the user
operates these controls. Wait for their go-ahead or their render prompt without polling, copying or rendering. Never
turn auto-approval on to skip this step.

## 5. Copy approved originals

Start when auto-approval is on, or when the user has reviewed the picks and says they are ready. Re-read
`.mosaic/selection.json`. Use only `approved` and `added_by_user`
items. Follow `order`, `highlights` and `userNote`. Exclude pending and removed items even if an old local copy exists.

```bash
media-bridge pull-approved --workspace .
```

Only approved items are copied, each verified with SHA-256. Check `failed` first and report any missing source.
Retry when it is available. If all three lists are empty, nothing is approved yet. Say so and wait.
Items in `skipped` are already verified copies.
Use the paths it returns, since clips with the same name are numbered (`IMG_0001_2.MOV`).

From here on, read only from `.mosaic/selected_media/` and write only inside `.mosaic/`. Never point an `ffmpeg` output,
a scratch file or a finished video at a phone, card or external drive, even if it has more free space.

## 6. Edit and render

```bash
media-bridge set-status --workspace . --state rendering --phase "Rendering Reel" --message "9:16, about 30 seconds"
mkdir -p .mosaic/temp_cache/render .mosaic/output
```

Build scratch files in `.mosaic/temp_cache/render/` and move only the finished video into `.mosaic/output/`, so Mosaic never shows
a half-written file. Normalize each segment first, then join them:

```bash
ffmpeg -v error -ss 13 -to 25 -i .mosaic/selected_media/IMG_4821.MOV -map 0:v:0 -map 0:a:0 \
  -vf "scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920,setsar=1,fps=30,format=yuv420p" \
  -c:v libx264 -crf 18 -preset medium -c:a aac -ar 48000 -ac 2 .mosaic/temp_cache/render/01.mp4

# .mosaic/temp_cache/render/list.txt has one line per segment: file '01.mp4'
ffmpeg -v error -f concat -safe 0 -i .mosaic/temp_cache/render/list.txt -c copy -movflags +faststart .mosaic/temp_cache/render/final.mp4
mv -n .mosaic/temp_cache/render/final.mp4 .mosaic/output/Goa_Sunset_Reel_v1_9x16.mp4
```

- Reels and Shorts are 1080x1920; full videos are 1920x1080 or 3840x2160. Shift the crop if the subject is off center.
- Every segment needs an audio track to join cleanly. For silent clips add
  `-f lavfi -i anullsrc=r=48000:cl=stereo` with `-map 1:a:0 -shortest`.
- iPhone footage is often HDR (`color_transfer=arib-std-b67` in `ffprobe`). Converting it straight to `yuv420p` looks
  washed out, so tone-map it if your tools can, and compare a frame with the original.
- `libx264` works on every system. Use a hardware encoder (`h264_videotoolbox` on macOS, `h264_nvenc`, `h264_vaapi` or
  `h264_qsv` elsewhere) only if `ffmpeg -encoders` lists it and a short test succeeds.
- For titles and subtitles, use a font this computer has. Pass its file to `drawtext` with `fontfile=`. Take the path
  from `fc-list` or the system font folder instead of assuming one.
- Never overwrite an earlier version. Use `_v2`, `_v3` and so on.
- Only use music the user supplied or has the rights to.

Check the result before calling it done: confirm duration and size with `ffprobe`, and look at frames from the
start, every cut and the end.

## 7. Finish

Always do this, even if rendering failed or the user cancelled (use `--state error` or `--state idle` then):

```bash
media-bridge clean-temp --workspace .
media-bridge set-status --workspace . --state completed --phase "Done" --message "1 video in .mosaic/output/"
```

Tell the user:

- which videos are in `.mosaic/output/`, with length and format
- which picks were used, and that they were approved automatically if auto-approval was on
- anything that could not be scanned, copied or rendered
- that temporary files were cleared, and that they can inspect or clear the cache, temporary files, copied
  originals and outputs at any time in Mosaic's **Storage** tab

If you started headless mode for this task, **ask the user whether to close it or keep it running** once `clean-temp`
has finished. Run `media-bridge headless stop --workspace .` if they want it closed. Leave it alone if it was already
running when you began, and never stop the desktop app.
