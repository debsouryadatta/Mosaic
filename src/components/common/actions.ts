/** Cross-view hand-offs and derived data for the Wave 2B views. */
import type { PromptContext } from '../../lib/prompts';
import {
  getMosaicStore,
  resolveTheme,
  selectActiveDevice,
  selectPickCounts,
  type MosaicState,
} from '../../store/useMosaicStore';
import type {
  BridgeInfo,
  MediaItem,
  MediaKind,
  OutputFile,
  SelectionFile,
  SelectionItem,
  StorageBucketInfo,
  StorageEntry,
  StorageInventory,
  ThemePreset,
} from '../../types/mosaic';
import { isVisual } from './media';

/* ---------- Theme ---------- */

export const THEMES: readonly { id: ThemePreset; label: string; short: string; hex: string }[] = [
  { id: 'dark-pure', label: 'Pure Black', short: 'Black', hex: '#000000' },
  { id: 'dark-carbon', label: 'Soft Carbon', short: 'Carbon', hex: '#0B0B0C' },
  { id: 'light-pure', label: 'Pure White', short: 'White', hex: '#FFFFFF' },
  { id: 'light-paper', label: 'Soft Paper', short: 'Paper', hex: '#F7F7F5' },
];

export function chooseTheme(theme: ThemePreset): void {
  const { settings, updateSettings } = getMosaicStore();
  // While matching the system, the light or dark sibling of the chosen preset could show instead.
  const matchSystemAppearance =
    settings.matchSystemAppearance && resolveTheme({ ...settings, theme }) === theme;
  void updateSettings({ theme, matchSystemAppearance });
}

/* ---------- Project folders, relative to the workspace ---------- */

export const TEMP_FOLDER = '.mosaic/temp_cache/';
export const PULLED_FOLDER = '.mosaic/selected_media/';
export const OUTPUT_FOLDER = '.mosaic/output/';

/* ---------- Outputs ---------- */

let requestedOutput: string | null = null;

/** Path of the output to show first. Remembered while the user visits other views. */
export const getRequestedOutput = () => requestedOutput;

export function rememberOutput(path: string | null): void {
  requestedOutput = path;
}

export function openOutput(path: string): void {
  rememberOutput(path);
  getMosaicStore().setActiveView('outputs');
}

export const entryPath = (bucket: StorageBucketInfo, entry: StorageEntry) =>
  `${bucket.path}/${entry.relativePath}`;

/** Windows paths use backslashes. Elsewhere a backslash can be part of a name, so it stays. */
const withSlashes = (path: string) =>
  /^([a-z]:)?\\/i.test(path) ? path.replaceAll('\\', '/') : path;

/** Path of an output inside `.mosaic/output/`, as `deleteStorageEntry` expects it. */
export function outputRelativePath(output: OutputFile, storage: StorageInventory | null): string {
  const path = withSlashes(output.path);
  const root = storage && `${withSlashes(storage.outputs.path)}/`;
  if (root && path.startsWith(root)) return path.slice(root.length);
  const folder = `/${OUTPUT_FOLDER}`;
  const at = path.lastIndexOf(folder);
  return at >= 0 ? path.slice(at + folder.length) : output.name;
}

/* ---------- Copy Prompt ---------- */

export interface Revision {
  /** Path relative to the workspace, e.g. `.mosaic/output/Reel_v2.mp4`. */
  file: string;
  atSec: number;
}

let requestedRevision: Revision | null = null;

export const getRequestedRevision = () => requestedRevision;

export function clearRequestedRevision(): void {
  requestedRevision = null;
}

/** Opens the Copy Prompt sheet with a revision request for one render. */
export function openRevision(revision: Revision): void {
  requestedRevision = revision;
  getMosaicStore().setShowCopyPrompt(true);
}

/** Describes what the library shows now, or null when no device is open. */
export function describeScope(state: MosaicState): string | null {
  const device = selectActiveDevice(state);
  if (!device) return null;
  return state.browseMode === 'folders' && state.activeFolderPath
    ? `${device.name}, folder ${state.activeFolderPath}`
    : device.name;
}

export function promptContext(state: MosaicState, filterScope: string | null = null): PromptContext {
  return {
    workspacePath: state.workspace?.path ?? '',
    deviceNames: state.devices
      .filter(({ status }) => status === 'ready' || status === 'mtp_fallback')
      .map(({ name }) => name),
    approvedCount: selectPickCounts(state).selected,
    filterScope,
    autoApprove: state.settings.autoApprove,
  };
}

/* ---------- Copied originals ---------- */

/** Same table as `media_type` in `src-tauri/src/devices/mod.rs`. Anything else is `other`. */
const EXTENSIONS: readonly [MediaKind, string][] = [
  ['photo', 'jpg jpeg heic heif png webp gif bmp tif tiff dng cr2 cr3 nef arw orf rw2 raw avif svg'],
  ['video', 'mov mp4 m4v mkv avi webm mts m2ts ts 3gp wmv flv'],
  ['audio', 'mp3 m4a wav aac flac ogg opus aiff aif alac wma caf amr mid midi'],
];

const KIND_BY_EXTENSION = new Map(
  EXTENSIONS.flatMap(([kind, list]) => list.split(' ').map((ext) => [ext, kind] as const)),
);

export interface LocalCopy {
  entry: StorageEntry;
  pick: SelectionItem | null;
  /** Opens the copy on this computer. Null when the bridge has no URL for it. */
  media: MediaItem | null;
}

interface LocalCopySources {
  storage: StorageInventory | null;
  selection: SelectionFile | null;
  /** The loaded library, for thumbnails and technical details. */
  library: readonly MediaItem[];
  bridge: BridgeInfo | null;
}

/** Path inside `.mosaic/selected_media/`, from either a relative or an absolute pulled path. */
export function pulledEntryPath(pick: SelectionItem): string | null {
  const path = pick.pulledLocalPath;
  if (!path) return null;
  const at = path.lastIndexOf(PULLED_FOLDER);
  return at >= 0 ? path.slice(at + PULLED_FOLDER.length) : path;
}

function deviceThumbUrl(pick: SelectionItem, bridge: BridgeInfo | null): string {
  if (!bridge) return '';
  const path = pick.relativePath.split('/').map(encodeURIComponent).join('/');
  const token = encodeURIComponent(bridge.token);
  return `${bridge.baseUrl}/thumb/${encodeURIComponent(pick.deviceId)}/${path}?token=${token}`;
}

/** Joins the files in `.mosaic/selected_media/` with the picks they came from, in storyboard order. */
export function listLocalCopies({
  storage,
  selection,
  library,
  bridge,
}: LocalCopySources): LocalCopy[] {
  const picks = new Map<string, SelectionItem>();
  for (const pick of selection?.items ?? []) {
    const path = pulledEntryPath(pick);
    if (path) picks.set(path, pick);
  }
  const originals = new Map(library.map((item) => [item.id, item]));

  const copies = (storage?.selectedMedia.entries ?? [])
    .filter((entry) => entry.kind === 'file')
    .map((entry): LocalCopy => {
      const pick = picks.get(entry.relativePath) ?? null;
      const original = pick ? originals.get(pick.mediaId) : undefined;
      const ext = entry.name.split('.').pop()?.toLowerCase() ?? '';
      const kind = pick?.kind || KIND_BY_EXTENSION.get(ext) || 'other';
      if (!entry.streamUrl) return { entry, pick, media: null };

      const media: MediaItem = {
        mimeType: '',
        ...original,
        id: pick?.mediaId ?? `local:${entry.relativePath}`,
        deviceId: pick?.deviceId ?? '',
        relativePath: entry.relativePath,
        folderPath: PULLED_FOLDER.slice(0, -1),
        filename: entry.name,
        kind,
        ext,
        sizeBytes: entry.bytes,
        modifiedAt: entry.modifiedAt,
        durationSec: pick?.durationSec ?? original?.durationSec,
        thumbUrl: isVisual(kind)
          ? (original?.thumbUrl ??
            (pick ? deviceThumbUrl(pick, bridge) : kind === 'photo' ? entry.streamUrl : ''))
          : '',
        streamUrl: entry.streamUrl,
      };
      return { entry, pick, media };
    });

  const order = (copy: LocalCopy) => copy.pick?.order ?? Infinity;
  return copies.sort((a, b) =>
    order(a) === order(b) ? a.entry.name.localeCompare(b.entry.name) : order(a) - order(b),
  );
}
