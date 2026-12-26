# Mosaic — V2 "Calm & Effortless" macOS Wireframe Architecture & Design System

This V2 specification preserves **100% of Mosaic's features** while eliminating visual clutter, dense chrome, and competing panels through **progressive disclosure, generous breathing room, and Apple-grade minimalist macOS restraint** (inspired by Apple Photos, Things 3, Linear, and T3 Code desktop).

## 1. Core De-Cluttering Principles (Mandatory Across All 12 Screens)
1. **Generous Whitespace & Breathing Room:** Never cram multiple dashboards, walls of metadata, or duplicate button rows into one frame. Give every section airy padding (`24px–32px`) and calm visual hierarchy.
2. **Progressive Disclosure Over Permanent Clutter:**
   - Hide secondary inspectors, raw CLI logs, technical EXIF tables, and multi-pill filter bars behind crisp single-trigger controls (`Filter ▾`, `ⓘ Inspector`, `Technical Specs ▸`, `Show log ▸`).
   - Show the **essential 3 things** up front; reveal power details on demand.
3. **Strict Monochrome Restraint:**
   - Pure Black (`#000000`), Soft Carbon (`#0B0B0C`), Pure White (`#FFFFFF`), Soft Paper (`#F7F7F5`).
   - ZERO noisy chrome colors, zero badge soup, zero heavy double borders. Let user photos/videos and `#10 Rhythm` (`/Users/debsouryadatta/Desktop/neel/Coding/3.0/Mosaic/assets/logo/mosaic-rhythm.png`) stand out effortlessly.
4. **Quiet, Minimal Persistent macOS Shell (`1280×760`, `12px` radius):**
   - **Calm Titlebar (`42px`):**
     - Left: macOS traffic lights (`12px`) · subtle sidebar icon · `#10 Rhythm` icon (`18×18`, `4.5px` radius) + Workspace selector (`Goa_Trip_2026 ▾`).
     - Center: **Clean open space** (NO giant boxed search input cluttering the titlebar!).
     - Right: Quiet `⌘K` search icon · subtle `🔒 Read-Only` indicator (clickable for safety sheet) · single crisp `Copy Prompt` button. (Only 3 quiet right-side controls!)
   - **Calm Left Sidebar (`216px`):**
     - **4 clean primary destinations** (generous `32px` row height, quiet tabular right-aligned count — no boxed badges!):
       - `Library`
       - `AI Picks` (`14`)
       - `Selected` (`12`)
       - `Outputs` (`3`)
     - **Devices** (clean 1-line device names only — NO 2-line GB/protocol subtitles cluttering every row!):
       - `iPhone 16 Pro` (only the active device quietly shows its subtle `All | Folders` inline toggle + indented folders when `Folders` is active)
       - `SANDISK_2TB`
       - `Pixel 9 Pro`
     - **Single quiet sidebar footer (`38px`):** `● System Ready` (opens Health) + `⚙` Settings gear.
   - **Whisper-Quiet Bottom Bar (`28px`):**
     - Left: `Read-Only USB` (quiet text + tiny lock icon — NO developer RAM/DOM telemetry in the main workspace!)
     - Center: Subtle live sync state (`Synced · 2m ago` or slim progress line only when agent is active)
     - Right: `Temp 1.42 GB · Clear` (or `Temp 0 MB ✓` when cleared — clean inline link, not a heavy bordered button).

## 2. Exact Monochrome Theme Tokens
1. **Pure Black (`dark-pure`, Default Dark):**
   - `--app-bg: #000000`, `--sidebar-bg: #050505`, `--titlebar-bg: #040404`, `--surface-1: #0C0C0C`, `--surface-2: #141414`, `--hover-bg: #161616`, `--active-bg: #1D1D1D`
   - `--border-subtle: rgba(255,255,255,0.075)`, `--border-default: rgba(255,255,255,0.12)`, `--border-strong: rgba(255,255,255,0.22)`
   - `--text-primary: #FFFFFF`, `--text-secondary: #9A9AA0`, `--text-tertiary: #5C5C62`, `--cta-bg: #FFFFFF`, `--cta-fg: #000000`
2. **Soft Carbon (`dark-carbon`):**
   - `--app-bg: #0B0B0C`, `--sidebar-bg: #101012`, `--titlebar-bg: #0F0F11`, `--surface-1: #161618`, `--surface-2: #1D1D20`, `--border-subtle: rgba(255,255,255,0.075)`, `--text-primary: #F5F5F7`, `--text-secondary: #98989D`, `--text-tertiary: #606066`, `--cta-bg: #F5F5F7`, `--cta-fg: #0B0B0C`
3. **Pure White (`light-pure`, Default Light):**
   - `--app-bg: #FFFFFF`, `--sidebar-bg: #FAFAFA`, `--titlebar-bg: #FCFCFC`, `--surface-1: #F5F5F6`, `--surface-2: #ECECEE`, `--hover-bg: #F3F3F5`, `--active-bg: #EAEAEF`
   - `--border-subtle: rgba(0,0,0,0.07)`, `--border-default: rgba(0,0,0,0.11)`, `--border-strong: rgba(0,0,0,0.2)`, `--text-primary: #000000`, `--text-secondary: #58585F`, `--text-tertiary: #8E8E93`, `--cta-bg: #000000`, `--cta-fg: #FFFFFF`
4. **Soft Paper (`light-paper`):**
   - `--app-bg: #F7F7F5`, `--sidebar-bg: #F1F1ED`, `--titlebar-bg: #F4F4F1`, `--surface-1: #EAEAE5`, `--surface-2: #E2E2DC`, `--border-subtle: rgba(0,0,0,0.075)`, `--text-primary: #111111`, `--text-secondary: #575752`, `--text-tertiary: #8A8A82`, `--cta-bg: #111111`, `--cta-fg: #F7F7F5`

## 3. Consistent Sample Project Data
- **Project:** `Goa_Trip_2026` (`~/Videos/Mosaic/Goa_Trip_2026`)
- **Recent Projects:** `Goa_Trip_2026`, `Tokyo_Street_Vlog`, `Product_Launch_Broll`, `Weekend_Hike_Reel`
- **Connected Devices:** `iPhone 16 Pro` (`4,218 items`, `68.4 GB`, `DCIM/100APPLE`..`103APPLE`), `SANDISK_2TB` (`1,104 items`, `Goa_Trip/Drone_4K`, `B-Roll`), `Pixel 9 Pro` (`612 items`, `ADB`)
- **Hero Clips:**
  - `IMG_4821.MOV` (`01:24`, `9:16 4K 60`, `318 MB`, AI Pick · Hook, Highlights: `00:13–00:25`, `00:41–00:49`)
  - `IMG_4809.MOV` (`00:46`, `9:16 4K 60`, `174 MB`, AI Pick · Build, Highlight: `00:08–00:19`)
  - `DJI_0214.MP4` (`02:18`, `16:9 4K 30`, `642 MB`, AI Pick · Peak, Highlight: `01:04–01:18`)
  - `IMG_4798.HEIC` (`Photo`, `4.2 MB`, Added by You)
  - `IMG_4792.MOV` (`00:32`, `9:16 4K 60`, `122 MB`, AI Pick · Outro, Highlight: `00:05–00:14`)
  - `IMG_4776.MOV` (`03:42`, `16:9 4K 30`, `890 MB`, Removed)
- **Final Outputs:** `Goa_Sunset_Reel_v2_9x16.mp4` (`00:34`, `9:16`, `48.2 MB`), `Goa_Sunset_Reel_v1_9x16.mp4` (`00:38`, `9:16`, `52.1 MB`), `Goa_Full_Travel_Film_16x9.mov` (`06:14`, `16:9 4K`, `1.12 GB`)

## 4. Inline Rendering & Scaling Rules (Mandatory)
- 100% self-contained HTML (inline CSS/JS/SVG, zero external CDNs).
- Local logo absolute path: `/Users/debsouryadatta/Desktop/neel/Coding/3.0/Mosaic/assets/logo/mosaic-rhythm.png`.
- `html`, `body`, and outer container MUST have `background: transparent`, NO outer card/border/side padding, NO `100vh`/`height: 100%`.
- Outer screen titles/captions use host variables (`var(--foreground)`, `var(--muted-foreground)`).
- Wrap every `1280×760` `.mac-window` inside a responsive `.stage-viewport` using `ResizeObserver` (`scale = Math.min(1, vp.clientWidth / 1280)`, `vp.style.height = Math.round(760 * scale) + 'px'`), with CSS fallback for `712px` width (`423px` height, `scale(0.55625)`).
- Total height of each 3-screen file at `width: 728px` MUST be **`1,520px – 1,850px`** (strictly `< 1,950px`).
- All media thumbnails/frames use refined, atmospheric SVG photography artwork (Goa sunset waves, coastal road, aerial turquoise bay, beach lantern cafe, dusk silhouette).
