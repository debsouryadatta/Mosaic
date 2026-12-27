/**
 * Typed Tauri IPC layer. This is the only module that talks to `@tauri-apps/*`.
 *
 * In a plain browser (`vite dev` without Tauri) reads resolve to honest empty values, events are
 * no-ops, and commands that need the native app reject with a readable message.
 */
import { invoke, isTauri } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { open } from '@tauri-apps/plugin-dialog';
import { openUrl } from '@tauri-apps/plugin-opener';
import type {
  AppSettings,
  BridgeInfo,
  DeviceInfo,
  FolderNode,
  HealthReport,
  MediaItem,
  OutputFile,
  PullResult,
  SelectionFile,
  StatusFile,
  StorageBucket,
  StorageEntryBucket,
  StorageInventory,
  WorkspaceInfo,
  WorkspaceSummary,
} from '../types/mosaic';

/** True inside the Mosaic app, false in a plain browser tab. */
export const isNativeApp = isTauri();

export const DEFAULT_SETTINGS: AppSettings = {
  theme: 'dark-pure',
  matchSystemAppearance: false,
  alwaysShowDurations: true,
  thumbnailCacheCapMb: 150,
  autoClearTempAfterRender: true,
  autoClearTempOnQuit: true,
  tempWarningGb: 2,
  defaultWorkspaceDir: '',
  autoApprove: true,
};

/** Tauri rejects with plain strings or serialized errors, not `Error` instances. */
export function toErrorMessage(error: unknown): string {
  if (typeof error === 'string' && error) return error;
  if (error && typeof error === 'object' && 'message' in error) {
    const { message } = error;
    if (typeof message === 'string' && message) return message;
  }
  return 'Something went wrong. Try again.';
}

/** Runs a command, or resolves to `browserValue` in browser preview. */
async function read<T>(command: string, browserValue: T, args?: Record<string, unknown>) {
  return isNativeApp ? invoke<T>(command, args) : browserValue;
}

/** Runs a command that has no meaning outside the native app. */
async function nativeOnly<T>(command: string, args?: Record<string, unknown>) {
  if (!isNativeApp) throw new Error('This action needs the Mosaic app. You are in browser preview.');
  return invoke<T>(command, args);
}

/* ---------- Commands (ARCHITECTURE.md section 3, same order) ---------- */

export const getBridgeInfo = () => read<BridgeInfo | null>('get_bridge_info', null);

/** Browser preview keeps settings in memory, so theme switching still works there. */
let browserSettings = DEFAULT_SETTINGS;

export const getSettings = () => read<AppSettings>('get_settings', browserSettings);

export function updateSettings(settings: AppSettings) {
  if (!isNativeApp) browserSettings = settings;
  return read<AppSettings>('update_settings', settings, { settings });
}

export const listRecentWorkspaces = () => read<WorkspaceSummary[]>('list_recent_workspaces', []);

export const openOrCreateWorkspace = (path: string) =>
  nativeOnly<WorkspaceInfo>('open_or_create_workspace', { path });

export const getActiveWorkspace = () => read<WorkspaceInfo | null>('get_active_workspace', null);

export const listDevices = () => read<DeviceInfo[]>('list_devices', []);

export const addLocalFolderDevice = (path: string) =>
  nativeOnly<DeviceInfo>('add_local_folder_device', { path });

export const listDeviceMedia = (deviceId: string, folderPath: string | null = null) =>
  read<MediaItem[]>('list_device_media', [], { deviceId, folderPath });

export const listDeviceFolders = (deviceId: string) =>
  read<FolderNode[]>('list_device_folders', [], { deviceId });

export const getSelection = () => nativeOnly<SelectionFile>('get_selection');

export const saveSelection = (selection: SelectionFile) =>
  nativeOnly<SelectionFile>('save_selection', { selection });

export const approvePending = (mediaIds: string[]) =>
  nativeOnly<[SelectionFile, number]>('approve_pending', { mediaIds });

export const getAgentStatus = () => nativeOnly<StatusFile>('get_agent_status');

export const pullApprovedMedia = (mediaIds: string[] | null = null) =>
  nativeOnly<PullResult>('pull_approved_media', { mediaIds });

export const listOutputs = () => read<OutputFile[]>('list_outputs', []);

export const getStorageInventory = () =>
  read<StorageInventory | null>('get_storage_inventory', null);

export const clearStorageBucket = (bucket: StorageBucket) =>
  nativeOnly<StorageInventory>('clear_storage_bucket', { bucket });

export const deleteStorageEntry = (bucket: StorageEntryBucket, relativePath: string) =>
  nativeOnly<StorageInventory>('delete_storage_entry', { bucket, relativePath });

export const runHealthCheck = () => read<HealthReport | null>('run_health_check', null);

export const revealInFinder = (path: string) => nativeOnly<void>('reveal_in_finder', { path });

/* ---------- Events (ARCHITECTURE.md section 4) ---------- */

export interface MosaicEventPayloads {
  'devices:updated': DeviceInfo[];
  /** Clip details arrived after a listing had already returned. */
  'media:updated': { deviceId: string };
  'selection:updated': SelectionFile;
  'status:updated': StatusFile;
  'outputs:updated': OutputFile[];
  'storage:updated': StorageInventory;
  /** An agent or another window changed the settings. */
  'settings:updated': AppSettings;
}

async function on<K extends keyof MosaicEventPayloads>(
  event: K,
  handler: (payload: MosaicEventPayloads[K]) => void,
): Promise<UnlistenFn> {
  if (!isNativeApp) return () => {};
  return listen<MosaicEventPayloads[K]>(event, ({ payload }) => handler(payload));
}

export const onDevicesUpdated = (handler: (devices: DeviceInfo[]) => void) =>
  on('devices:updated', handler);

export const onMediaUpdated = (
  handler: (payload: MosaicEventPayloads['media:updated']) => void,
) => on('media:updated', handler);

export const onSelectionUpdated = (handler: (selection: SelectionFile) => void) =>
  on('selection:updated', handler);

export const onStatusUpdated = (handler: (status: StatusFile) => void) =>
  on('status:updated', handler);

export const onOutputsUpdated = (handler: (outputs: OutputFile[]) => void) =>
  on('outputs:updated', handler);

export const onStorageUpdated = (handler: (storage: StorageInventory) => void) =>
  on('storage:updated', handler);

export const onSettingsUpdated = (handler: (settings: AppSettings) => void) =>
  on('settings:updated', handler);

/* ---------- Plugins ---------- */

/** Opens the native folder picker. Resolves to `null` when the user cancels. */
export async function pickFolder(
  options: { title?: string; defaultPath?: string } = {},
): Promise<string | null> {
  if (!isNativeApp) throw new Error('Choosing a folder needs the Mosaic app.');
  return open({ ...options, directory: true, multiple: false, canCreateDirectories: true });
}

/** Opens a web link in the default browser instead of inside the app window. */
export async function openExternal(url: string): Promise<void> {
  if (isNativeApp) await openUrl(url);
  else window.open(url, '_blank', 'noopener,noreferrer');
}
