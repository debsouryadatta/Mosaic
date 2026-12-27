---
name: media-curator
description: Find the best moments in photos and videos on a connected iPhone, Android phone, camera card or drive, propose them for review in Mosaic, and edit approved clips into Reels, Shorts or full videos. Use when the user asks to pick, review, shortlist or analyze footage from a device, or to make a video from it, inside a Mosaic workspace.
---

# Media curator

Work through the steps in order. Steps 1 to 4 end with a proposal; steps 5 to 7 start only after the user
approves picks in Mosaic. The rules in `AGENTS.md` always apply: devices are read-only, only the user approves,
and temporary files are cleaned at the end. `AGENTS.md` also explains how to locate `media-bridge`.

## 1. Agree on scope

```bash
media-bridge devices
media-bridge folders --device <id>
media-bridge list --device <id> --folder DCIM/102APPLE --kind video --limit 100
```

Settle three things: which folders or dates to look at, what to make (Reel or Short 9:16, full video 16:9), and
roughly how long. Ask only for what the request leaves open. If the scope is hundreds of clips, say so and
suggest a narrower one before starting. Use `metadata` for duration, resolution, fps and orientation.

```bash
media-bridge set-status --workspace . --agent "<your name>" --state analyzing \
  --phase "Pass 1/2: Full-length scan" --processed 0 --total <clips in scope>
```

`--total` must count every clip and photo in scope, because Mosaic uses it to show what has not been scanned.

## 2. Pass 1: scan every clip from start to end

For **each** clip in scope:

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

  Take the folder from `framesDir` in the command's output; clips that share a name get separate folders. Each
  filename ends with its exact time: `IMG_4821_t00014.000.jpg` is 14.0 seconds in.
- Split long clips with `--start` and `--end`. Coverage adds the ranges together.
- `unscannedRanges` must be empty before you move on. If a command reports `incomplete_extraction`, run it again
  for the missing range.
- Use the audio. Transcribe speech if a local tool such as `whisper-cli` is available, and find quiet and loud
  parts with `ffmpeg -i <wav> -af silencedetect=n=-35dB:d=0.6,ebur128 -f null -`. A laugh, a reaction or a
  clean sentence is often the reason to keep a clip. `"hasAudio": false` just means the clip is silent.
- Photos work with `extract-frames` too. It converts HEIC and DNG to a JPEG you can open.
- Write down candidate moments as you go, with start and end times. `.mosaic/temp_cache/` can be emptied between clips
  if space runs low (`media-bridge storage --workspace .`); coverage is kept.

**Check coverage before Pass 2.** Open `.mosaic/status.json`: `coveragePercent` must be 100 and `skippedSegments` 0. Fix
any gap. If a file cannot be read, tell the user which one and why instead of leaving it out silently.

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
media-bridge set-status --workspace . --state idle --phase "Waiting for your review" --message "12 picks ready to review in Mosaic"
```

- `reason` should say what is in the shot and why it earns its place, so the user can judge it without you.
- `role` places it in the story: Hook, Build, Detail, Peak, Ending.
- Send the complete list each time. Your earlier proposals are replaced, but anything the user approved, added or
  removed is kept as they left it.

**Then stop and hand over.** Ask the user to review the picks in Mosaic and tell you when they are done. Do not
copy or render anything yet, and do not poll in a loop.

## 5. Copy approved originals

When the user says they are ready, re-read `.mosaic/selection.json`. They may have changed the order, added clips or left
a `userNote`; follow those notes.

```bash
media-bridge pull-approved --workspace .
```

Only approved items are copied, each verified with SHA-256. If `pulled` and `skipped` are both empty, nothing is
approved yet: say so and wait. If anything is in `failed`, tell the user and retry once the device is connected.
Use the paths it returns, since clips with the same name are numbered (`IMG_0001_2.MOV`).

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
- anything that could not be scanned, copied or rendered
- that temporary files were cleared, and that they can inspect or clear the cache, temporary files, copied
  originals and outputs at any time in Mosaic's **Storage** tab
