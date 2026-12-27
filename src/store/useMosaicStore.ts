/**
 * App-wide reactive store built on `useSyncExternalStore`.
 *
 * Components subscribe with a selector: `useMosaicStore((s) => s.devices)`. Actions live on the
 * same object and never change identity. Call `startMosaicStore()` once before rendering.
 */
import { useRef, useSyncExternalStore } from 'react';
import { getPlatform, type PlatformInfo } from '../lib/platform';
import * as api from '../lib/tauri';
import type {
  ActiveView,
  AppSettings,
  BridgeInfo,
  BrowseMode,
  DeviceInfo,
  FolderNode,
  HealthReport,
  MediaItem,
  OutputFile,
  PullResult,
  SelectionFile,
  SelectionItem,
  StatusFile,
  StorageBucket,
  StorageEntryBucket,
  StorageInventory,
  ThemePreset,
  WorkspaceInfo,
  WorkspaceSummary,
} from '../types/mosaic';

/* ---------- Shape ---------- */

export interface Toast {
  id: number;
  message: string;
  tone: 'info' | 'error';
}

export type PickAction =
  | { type: 'approve' }
  | { type: 'remove' }
  /** Adds a clip the agent did not pick, or restores a removed one. */
  | { type: 'add' }
  /** Returns a pick to "needs review". */
  | { type: 'reset' }
  /** Saves a note. A clip that is not a pick yet is added first. */
  | { type: 'note'; note: string };

export interface MosaicState {
  /** False until the first load has settled. */
  ready: boolean;
  bridge: BridgeInfo | null;
  settings: AppSettings;
  workspace: WorkspaceInfo | null;
  openingWorkspace: boolean;
  recentWorkspaces: WorkspaceSummary[];

  devices: DeviceInfo[];
  activeDeviceId: string | null;
  browseMode: BrowseMode;
  activeFolderPath: string | null;
  folders: FolderNode[];
  media: MediaItem[];
  loadingMedia: boolean;
  mediaError: string | null;

  selection: SelectionFile | null;
  agentStatus: StatusFile | null;
  outputs: OutputFile[];
  storage: StorageInventory | null;
  health: HealthReport | null;
  checkingHealth: boolean;
  approvingAll: boolean;
  pulling: boolean;

  activeView: ActiveView;
  previewMedia: MediaItem | null;
  previewInitialTime: number;
  showCopyPrompt: boolean;
  showCommandPalette: boolean;
  showReadOnlySheet: boolean;
  toast: Toast | null;
}

/**
 * Actions never reject. Failures show a toast and resolve to `false` or `null`.
 */
export interface MosaicActions {
  /** Opens `path`, or asks for a folder when omitted. */
  openWorkspace: (path?: string) => Promise<boolean>;
  refreshDevices: () => Promise<void>;
  selectDevice: (deviceId: string) => Promise<void>;
  setBrowseMode: (mode: BrowseMode) => Promise<void>;
  selectFolder: (folderPath: string | null) => Promise<void>;
  refreshMedia: () => Promise<void>;
  /** Mounts a local folder as a read-only device. Asks for a folder when `path` is omitted. */
  addLocalFolder: (path?: string) => Promise<boolean>;

  /** Applies a review decision and writes `.mosaic/selection.json`. */
  updatePickStatus: (
    target: MediaItem | SelectionItem | string,
    action: PickAction,
  ) => Promise<boolean>;
  /** Approves the pending AI picks from the review screen in a single save. */
  approveAllPicks: () => Promise<boolean>;
  /** Copies the given picks, or every approved pick when omitted. */
  pullApproved: (mediaIds?: string[]) => Promise<PullResult | null>;

  refreshStorage: () => Promise<void>;
  /** Deletes local files only. Views must confirm permanent buckets before calling. */
  clearStorageBucket: (bucket: StorageBucket) => Promise<boolean>;
  deleteStorageEntry: (bucket: StorageEntryBucket, relativePath: string) => Promise<boolean>;

  runHealth: () => Promise<void>;
  updateSettings: (patch: Partial<AppSettings>) => Promise<boolean>;
  revealInFinder: (path: string) => Promise<void>;

  setActiveView: (view: ActiveView) => void;
  openPreview: (media: MediaItem, initialTime?: number) => void;
  closePreview: () => void;
  setShowCopyPrompt: (show: boolean) => void;
  setShowCommandPalette: (show: boolean) => void;
  setShowReadOnlySheet: (show: boolean) => void;
  showToast: (message: string, tone?: Toast['tone']) => void;
  dismissToast: () => void;
}

export type MosaicStore = MosaicState & MosaicActions;

/* ---------- Core ---------- */

const listeners = new Set<() => void>();

function setState(patch: Partial<MosaicState>): void {
  store = { ...store, ...patch };
  listeners.forEach((listener) => listener());
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/**
 * Orders writes to one slice of state. A slow response is dropped when a newer request or a live
 * event has already claimed the slice.
 */
type Slice =
  | 'devices'
  | 'folders'
  | 'media'
  | 'selection'
  | 'status'
  | 'outputs'
  | 'storage'
  | 'settings';

const revisions: Partial<Record<Slice, number>> = {};

function claim(slice: Slice): () => boolean {
  const revision = (revisions[slice] ?? 0) + 1;
  revisions[slice] = revision;
  return () => revisions[slice] === revision;
}

async function refresh<T>(
  slice: Slice,
  load: () => Promise<T>,
  apply: (value: T) => void,
): Promise<void> {
  const isCurrent = claim(slice);
  try {
    const value = await load();
    if (isCurrent()) apply(value);
  } catch (error) {
    if (isCurrent()) reportError(error);
  }
}

/* ---------- Toasts ---------- */

let toastId = 0;
let toastTimer: ReturnType<typeof setTimeout> | undefined;

function showToast(message: string, tone: Toast['tone'] = 'info'): void {
  clearTimeout(toastTimer);
  toastId += 1;
  setState({ toast: { id: toastId, message, tone } });
  toastTimer = setTimeout(dismissToast, tone === 'error' ? 6000 : 3000);
}

function dismissToast(): void {
  clearTimeout(toastTimer);
  if (store.toast) setState({ toast: null });
}

function reportError(error: unknown): void {
  showToast(api.toErrorMessage(error), 'error');
}

/* ---------- Theme ---------- */

const THEME_STORAGE_KEY = 'mosaic.theme';
const THEME_PAIRS: Record<ThemePreset, { dark: ThemePreset; light: ThemePreset }> = {
  'dark-pure': { dark: 'dark-pure', light: 'light-pure' },
  'light-pure': { dark: 'dark-pure', light: 'light-pure' },
  'dark-carbon': { dark: 'dark-carbon', light: 'light-paper' },
  'light-paper': { dark: 'dark-carbon', light: 'light-paper' },
};
const systemDark = window.matchMedia('(prefers-color-scheme: dark)');

/** The preset on screen, after "Match System Appearance" picks the light or dark sibling. */
export function resolveTheme(settings: AppSettings): ThemePreset {
  if (!settings.matchSystemAppearance) return settings.theme;
  return THEME_PAIRS[settings.theme][systemDark.matches ? 'dark' : 'light'];
}

function applyTheme(): void {
  const theme = resolveTheme(store.settings);
  document.documentElement.dataset.theme = theme;
  try {
    localStorage.setItem(THEME_STORAGE_KEY, theme);
  } catch {
    // Storage only avoids a flash of the wrong theme at launch.
  }
}

/** Restores the last theme before Rust answers, so launch does not flash. */
function restoreCachedTheme(): void {
  try {
    const cached = localStorage.getItem(THEME_STORAGE_KEY);
    if (cached && Object.hasOwn(THEME_PAIRS, cached)) document.documentElement.dataset.theme = cached;
  } catch {
    // Keep the default from index.html.
  }
}

/* ---------- Devices, folders, media ---------- */

/** True when a media item plays from this computer instead of a device. */
export const isLocalCopy = (media: MediaItem): boolean => media.streamUrl.includes('/local/file?');

const isBrowsable = (device: DeviceInfo) =>
  device.status === 'ready' || device.status === 'mtp_fallback';

function firstLeafFolder(folders: FolderNode[]): string | null {
  for (const folder of folders) {
    if (folder.children.length > 0) return firstLeafFolder(folder.children) ?? folder.path;
    if (folder.itemCount > 0) return folder.path;
  }
  return folders[0]?.path ?? null;
}

/** A silent load keeps the current list on screen, and ignores errors while there is one. */
async function loadMedia({ silent = false } = {}): Promise<void> {
  const device = selectActiveDevice(store);
  const isCurrent = claim('media');
  if (!device || !isBrowsable(device)) {
    setState({ media: [], loadingMedia: false, mediaError: null });
    return;
  }
  const folderPath = store.browseMode === 'folders' ? store.activeFolderPath : null;
  if (!silent) setState({ loadingMedia: true, mediaError: null });
  try {
    const media = await api.listDeviceMedia(device.id, folderPath);
    if (isCurrent()) setState({ media, loadingMedia: false });
  } catch (error) {
    // A silent load can replace a visible one that was still running, and then has to report for it.
    if (!isCurrent() || (silent && !store.loadingMedia)) return;
    // Shown in place by the library, so no toast.
    setState({ media: [], loadingMedia: false, mediaError: api.toErrorMessage(error) });
  }
}

/** Picks up durations and formats that were read after the list was first shown. */
function applyMediaUpdate(deviceId: string): void {
  if (deviceId !== store.activeDeviceId) return;
  // Without a list on screen or on its way, the next load brings the new details anyway.
  if (store.media.length > 0 || store.loadingMedia) void loadMedia({ silent: true });
}

/** Loads what the active device and browse mode need. */
async function loadLibrary(): Promise<void> {
  const device = selectActiveDevice(store);
  if (store.browseMode === 'folders' && device && isBrowsable(device)) {
    await refresh(
      'folders',
      () => api.listDeviceFolders(device.id),
      (folders) =>
        setState({ folders, activeFolderPath: store.activeFolderPath ?? firstLeafFolder(folders) }),
    );
    // The device or mode changed while folders were loading, and that change loads its own media.
    if (store.activeDeviceId !== device.id || store.browseMode !== 'folders') return;
  }
  await loadMedia();
}

async function activateDevice(deviceId: string | null): Promise<void> {
  claim('folders');
  setState({ activeDeviceId: deviceId, activeFolderPath: null, folders: [], media: [] });
  await loadLibrary();
}

function applyDevices(devices: DeviceInfo[]): void {
  const previous = selectActiveDevice(store);
  setState({ devices });

  // A copy on this computer keeps playing without the device it came from.
  const preview = store.previewMedia;
  if (preview && !isLocalCopy(preview)) {
    const source = devices.find((device) => device.id === preview.deviceId);
    if (!source || !isBrowsable(source)) closePreview();
  }

  const current = selectActiveDevice(store);
  if (!current || current.status === 'disconnected') {
    const nextId = (devices.find(isBrowsable) ?? current ?? devices[0])?.id ?? null;
    if (nextId !== store.activeDeviceId) {
      void activateDevice(nextId);
      return;
    }
  }
  const changed =
    previous?.status !== current?.status || previous?.itemCount !== current?.itemCount;
  if (changed) void loadLibrary();
}

async function refreshDevices(): Promise<void> {
  await refresh('devices', api.listDevices, applyDevices);
}

async function selectDevice(deviceId: string): Promise<void> {
  setState({ activeView: 'library' });
  if (deviceId !== store.activeDeviceId) await activateDevice(deviceId);
}

async function setBrowseMode(mode: BrowseMode): Promise<void> {
  if (mode === store.browseMode) return;
  setState({ browseMode: mode, activeFolderPath: null, media: [] });
  await loadLibrary();
}

async function selectFolder(folderPath: string | null): Promise<void> {
  setState({ browseMode: 'folders', activeFolderPath: folderPath, activeView: 'library' });
  await loadMedia();
}

async function addLocalFolder(path?: string): Promise<boolean> {
  try {
    const folder = path ?? (await api.pickFolder({ title: 'Browse a local folder' }));
    if (!folder) return false;
    const device = await api.addLocalFolderDevice(folder);
    if (!store.devices.some(({ id }) => id === device.id)) {
      setState({ devices: [...store.devices, device] });
    }
    await selectDevice(device.id);
    return true;
  } catch (error) {
    reportError(error);
    return false;
  }
}

/* ---------- Selection ----------
 * The agent and the user both write .mosaic/selection.json. Each user edit is a small function that is
 * shown immediately, then replayed on a fresh copy of the file when it is saved. Agent changes
 * that land in between survive, and a failed save simply drops the edit from the screen.
 */

type SelectionEdit = (file: SelectionFile) => SelectionFile;

let savedSelection: SelectionFile | null = null;
let pendingEdits: SelectionEdit[] = [];
let selectionQueue: Promise<unknown> = Promise.resolve();

const emptySelection = (): SelectionFile => ({
  version: 1,
  updatedAt: new Date().toISOString(),
  updatedBy: 'user',
  items: [],
});

function publishSelection(): void {
  const base = savedSelection ?? (pendingEdits.length > 0 ? emptySelection() : null);
  setState({ selection: base && pendingEdits.reduce((file, edit) => edit(file), base) });
}

function applySelection(selection: SelectionFile | null): void {
  savedSelection = selection;
  publishSelection();
}

/** True for picks that should be copied and rendered. */
export const isApprovedPick = (item: SelectionItem): boolean =>
  item.status === 'approved' || item.status === 'added_by_user';

const toSelectionItem = (media: MediaItem): SelectionItem => ({
  mediaId: media.id,
  deviceId: media.deviceId,
  relativePath: media.relativePath,
  filename: media.filename,
  kind: media.kind,
  durationSec: media.durationSec,
  sizeBytes: media.sizeBytes,
  status: 'added_by_user',
  order: 0,
  highlights: [],
});

function applyPickAction(item: SelectionItem, action: PickAction): SelectionItem {
  switch (action.type) {
    case 'approve':
      return { ...item, status: 'approved' };
    case 'remove':
      return { ...item, status: 'removed_by_user' };
    case 'add':
      return { ...item, status: 'added_by_user' };
    case 'reset':
      return { ...item, status: 'ai_pick' };
    case 'note':
      return { ...item, userNote: action.note.trim() || null };
  }
}

function createPickEdit(
  target: MediaItem | SelectionItem | string,
  action: PickAction,
): SelectionEdit {
  const updatedAt = new Date().toISOString();
  const mediaId =
    typeof target === 'string' ? target : 'mediaId' in target ? target.mediaId : target.id;

  return (file) => {
    let items: SelectionItem[];
    if (file.items.some((item) => item.mediaId === mediaId)) {
      items = file.items.map((item) =>
        item.mediaId === mediaId ? applyPickAction(item, action) : item,
      );
    } else {
      // Nothing to remove or reset, and a bare id is not enough to create an entry.
      if (typeof target === 'string' || action.type === 'remove' || action.type === 'reset') {
        return file;
      }
      const base = 'mediaId' in target ? target : toSelectionItem(target);
      const order = file.items.reduce((max, item) => Math.max(max, item.order), 0) + 1;
      items = [...file.items, applyPickAction({ ...base, order }, action)];
    }
    return { ...file, items, updatedAt, updatedBy: 'user' };
  };
}

async function refreshSelection(): Promise<void> {
  if (store.workspace) await refresh('selection', api.getSelection, applySelection);
}

async function updatePickStatus(
  target: MediaItem | SelectionItem | string,
  action: PickAction,
): Promise<boolean> {
  if (!store.workspace || store.openingWorkspace) {
    showToast('Open a project before you review clips.');
    return false;
  }
  const edit = createPickEdit(target, action);
  pendingEdits.push(edit);
  publishSelection();

  const save = selectionQueue.then(async () => {
    try {
      const saved = await api.saveSelection(edit(await api.getSelection()));
      claim('selection');
      savedSelection = saved;
      return true;
    } catch (error) {
      reportError(error);
      return false;
    } finally {
      pendingEdits = pendingEdits.filter((pending) => pending !== edit);
      publishSelection();
    }
  });
  selectionQueue = save;
  return save;
}

async function approveAllPicks(): Promise<boolean> {
  if (!store.workspace || store.openingWorkspace || store.approvingAll) return false;
  const ids = store.selection?.items.filter((item) => item.status === 'ai_pick').map((item) => item.mediaId);
  if (!ids?.length) return false;

  // A note may be saving on blur. Queue behind it, and keep later edits and project
  // switches behind this request. The native command checks which IDs are still pending.
  setState({ approvingAll: true });
  const save = selectionQueue.then(async () => {
    try {
      const [saved, count] = await api.approvePending(ids);
      claim('selection');
      applySelection(saved);
      showToast(count ? `Approved ${count} ${count === 1 ? 'pick' : 'picks'}.` : 'No pending picks left to approve.');
      return true;
    } catch (error) {
      reportError(error);
      return false;
    } finally {
      setState({ approvingAll: false });
    }
  });
  selectionQueue = save;
  return save;
}

async function pullApproved(mediaIds?: string[]): Promise<PullResult | null> {
  if (store.pulling) return null;
  setState({ pulling: true });
  try {
    await selectionQueue;
    const ids =
      mediaIds ?? (store.selection?.items ?? []).filter(isApprovedPick).map((item) => item.mediaId);
    if (ids.length === 0) {
      showToast('Approve at least one clip first.');
      return null;
    }
    const result = await api.pullApprovedMedia(ids);
    const failed = result.failed.length;
    if (failed > 0) {
      showToast(`${failed} ${failed === 1 ? 'clip' : 'clips'} could not be copied.`, 'error');
    } else {
      showToast('Approved clips copied and verified.');
    }
    return result;
  } catch (error) {
    reportError(error);
    return null;
  } finally {
    setState({ pulling: false });
    await Promise.all([refreshSelection(), refreshStorage()]);
  }
}

/* ---------- Status, outputs, storage ---------- */

async function refreshStatus(): Promise<void> {
  if (!store.workspace) return;
  await refresh('status', api.getAgentStatus, (agentStatus) => setState({ agentStatus }));
}

async function refreshOutputs(): Promise<void> {
  if (!store.workspace) return;
  await refresh('outputs', api.listOutputs, (outputs) => setState({ outputs }));
}

async function refreshStorage(): Promise<void> {
  await refresh('storage', api.getStorageInventory, (storage) => setState({ storage }));
}

/** Runs a local delete, then re-reads every slice that can point at the deleted files. */
async function changeStorage(run: () => Promise<StorageInventory>): Promise<boolean> {
  try {
    const storage = await run();
    claim('storage');
    setState({ storage });
    return true;
  } catch (error) {
    reportError(error);
    // A failed clear can still have removed some files.
    void refreshStorage();
    return false;
  } finally {
    await Promise.all([refreshSelection(), refreshStatus(), refreshOutputs()]);
  }
}

const clearStorageBucket = (bucket: StorageBucket) =>
  changeStorage(() => api.clearStorageBucket(bucket));

const deleteStorageEntry = (bucket: StorageEntryBucket, relativePath: string) =>
  changeStorage(() => api.deleteStorageEntry(bucket, relativePath));

/* ---------- Workspace ---------- */

async function refreshRecentWorkspaces(): Promise<void> {
  try {
    setState({ recentWorkspaces: await api.listRecentWorkspaces() });
  } catch (error) {
    reportError(error);
  }
}

async function loadWorkspaceFiles(): Promise<void> {
  await Promise.all([refreshSelection(), refreshStatus(), refreshOutputs(), refreshStorage()]);
}

async function openWorkspace(path?: string): Promise<boolean> {
  if (store.openingWorkspace) return false;
  setState({ openingWorkspace: true });
  try {
    const folder =
      path ??
      (await api.pickFolder({
        title: 'Choose a project folder',
        defaultPath: store.settings.defaultWorkspaceDir || undefined,
      }));
    if (!folder) return false;

    // Rust switches workspaces as soon as this command runs, so finish saving to the old one.
    await selectionQueue;
    const workspace = await api.openOrCreateWorkspace(folder);
    savedSelection = null;
    setState({
      workspace,
      selection: null,
      agentStatus: null,
      outputs: [],
      storage: null,
      activeView: 'library',
    });
    await Promise.all([
      loadWorkspaceFiles(),
      refreshRecentWorkspaces(),
      // The project can carry its own .mosaic/settings.json.
      refresh('settings', api.getSettings, applySettings),
    ]);
    return true;
  } catch (error) {
    reportError(error);
    return false;
  } finally {
    setState({ openingWorkspace: false });
  }
}

/* ---------- Health and settings ---------- */

async function runHealth(): Promise<void> {
  if (store.checkingHealth) return;
  setState({ checkingHealth: true });
  try {
    setState({ health: await api.runHealthCheck() });
  } catch (error) {
    reportError(error);
  } finally {
    setState({ checkingHealth: false });
  }
}

/** Changes that are still being saved. They stay on screen when an agent changes something else. */
let pendingSettings: Partial<AppSettings>[] = [];
let settingsQueue: Promise<unknown> = Promise.resolve();

function applySettings(settings: AppSettings): void {
  setState({ settings: Object.assign({}, settings, ...pendingSettings) });
  applyTheme();
}

async function updateSettings(patch: Partial<AppSettings>): Promise<boolean> {
  const isCurrent = claim('settings');
  pendingSettings.push(patch);
  applySettings(store.settings);
  const settle = () => {
    pendingSettings = pendingSettings.filter((pending) => pending !== patch);
  };

  const save = settingsQueue.then(async () => {
    try {
      // Merge onto the saved file, so defaults still on screen can never overwrite real values.
      const saved = await api.updateSettings({ ...(await api.getSettings()), ...patch });
      settle();
      if (isCurrent()) applySettings(saved);
      if (patch.thumbnailCacheCapMb !== undefined) void refreshStorage();
      return true;
    } catch (error) {
      settle();
      reportError(error);
      await refresh('settings', api.getSettings, applySettings);
      return false;
    }
  });
  settingsQueue = save;
  return save;
}

/* ---------- UI ---------- */

function openPreview(media: MediaItem, initialTime = 0): void {
  setState({ previewMedia: media, previewInitialTime: initialTime });
}

function closePreview(): void {
  setState({ previewMedia: null, previewInitialTime: 0 });
}

async function revealInFinder(path: string): Promise<void> {
  try {
    await api.revealInFinder(path);
  } catch (error) {
    reportError(error);
  }
}

/* ---------- Store ---------- */

const actions: MosaicActions = {
  openWorkspace,
  refreshDevices,
  selectDevice,
  setBrowseMode,
  selectFolder,
  refreshMedia: loadLibrary,
  addLocalFolder,
  updatePickStatus,
  approveAllPicks,
  pullApproved,
  refreshStorage,
  clearStorageBucket,
  deleteStorageEntry,
  runHealth,
  updateSettings,
  revealInFinder,
  setActiveView: (activeView) => setState({ activeView }),
  openPreview,
  closePreview,
  setShowCopyPrompt: (showCopyPrompt) => setState({ showCopyPrompt }),
  setShowCommandPalette: (showCommandPalette) => setState({ showCommandPalette }),
  setShowReadOnlySheet: (showReadOnlySheet) => setState({ showReadOnlySheet }),
  showToast,
  dismissToast,
};

let store: MosaicStore = {
  ready: false,
  bridge: null,
  settings: api.DEFAULT_SETTINGS,
  workspace: null,
  openingWorkspace: false,
  recentWorkspaces: [],
  devices: [],
  activeDeviceId: null,
  browseMode: 'all',
  activeFolderPath: null,
  folders: [],
  media: [],
  loadingMedia: false,
  mediaError: null,
  selection: null,
  agentStatus: null,
  outputs: [],
  storage: null,
  health: null,
  checkingHealth: false,
  approvingAll: false,
  pulling: false,
  activeView: 'welcome',
  previewMedia: null,
  previewInitialTime: 0,
  showCopyPrompt: false,
  showCommandPalette: false,
  showReadOnlySheet: false,
  toast: null,
  ...actions,
};

export const getMosaicStore = (): MosaicStore => store;

/* ---------- Hook and selectors ---------- */

function shallowEqual(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== 'object' || typeof b !== 'object' || !a || !b) return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const left = a as Record<string, unknown>;
  const right = b as Record<string, unknown>;
  const keys = Object.keys(left);
  return (
    keys.length === Object.keys(right).length &&
    keys.every((key) => Object.hasOwn(right, key) && Object.is(left[key], right[key]))
  );
}

/**
 * Subscribes to part of the store. Selectors may build a new object or array on each call, because
 * results are compared shallowly. Without a selector the component re-renders on every change.
 */
export function useMosaicStore(): MosaicStore;
export function useMosaicStore<T>(selector: (store: MosaicStore) => T): T;
export function useMosaicStore<T>(selector?: (store: MosaicStore) => T): T | MosaicStore {
  const selected = useRef<{ value: T } | null>(null);
  return useSyncExternalStore<T | MosaicStore>(subscribe, () => {
    if (!selector) return store;
    const value = selector(store);
    if (!selected.current || !shallowEqual(selected.current.value, value)) {
      selected.current = { value };
    }
    return selected.current.value;
  });
}

export const selectActiveDevice = (state: MosaicState): DeviceInfo | null =>
  state.devices.find((device) => device.id === state.activeDeviceId) ?? null;

/** Shortcuts and file manager names for the system Mosaic runs on. */
export const selectPlatform = (state: MosaicState): PlatformInfo =>
  getPlatform(state.health?.systemSummary.os);

export interface PickCounts {
  total: number;
  needsReview: number;
  approved: number;
  added: number;
  removed: number;
  /** Approved by the user plus added by the user: what gets copied and rendered. */
  selected: number;
}

export function selectPickCounts(state: MosaicState): PickCounts {
  const items = state.selection?.items ?? [];
  const count = (status: SelectionItem['status']) =>
    items.filter((item) => item.status === status).length;
  const approved = count('approved');
  const added = count('added_by_user');
  return {
    total: items.length,
    needsReview: count('ai_pick'),
    approved,
    added,
    removed: count('removed_by_user'),
    selected: approved + added,
  };
}

/* ---------- Startup ---------- */

/** Subscribes before the first read, so nothing that changes during startup is missed. */
async function subscribeToEvents(): Promise<void> {
  await Promise.all([
    api.onDevicesUpdated((devices) => {
      claim('devices');
      applyDevices(devices);
    }),
    api.onMediaUpdated(({ deviceId }) => applyMediaUpdate(deviceId)),
    api.onSelectionUpdated((selection) => {
      claim('selection');
      applySelection(selection);
    }),
    api.onStatusUpdated((agentStatus) => {
      claim('status');
      setState({ agentStatus });
    }),
    api.onOutputsUpdated((outputs) => {
      claim('outputs');
      setState({ outputs });
    }),
    api.onStorageUpdated((storage) => {
      claim('storage');
      setState({ storage });
    }),
    api.onSettingsUpdated((settings) => {
      claim('settings');
      applySettings(settings);
    }),
  ]);
}

async function loadInitialState(): Promise<void> {
  const [bridge, workspace] = await Promise.all([
    api.getBridgeInfo(),
    api.getActiveWorkspace(),
    refresh('settings', api.getSettings, applySettings),
    refreshRecentWorkspaces(),
  ]);
  setState({ bridge, workspace, activeView: workspace ? 'library' : 'welcome' });
  // Device discovery can take seconds on a cold USB bus, so it does not hold back the first screen.
  void refreshDevices();
  void runHealth();
  await loadWorkspaceFiles();
}

let started = false;

export async function startMosaicStore(): Promise<void> {
  if (started) return;
  started = true;
  restoreCachedTheme();
  systemDark.addEventListener('change', applyTheme);
  try {
    await subscribeToEvents();
    await loadInitialState();
  } catch (error) {
    reportError(error);
  } finally {
    setState({ ready: true });
  }
}
