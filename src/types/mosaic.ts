/**
 * Shared contracts from ARCHITECTURE.md section 2 (serde camelCase on the Rust side).
 *
 * `Maybe<T>` marks values that Rust models as `Option<T>`: they can arrive as `null` or be omitted.
 */
export type Maybe<T> = T | null | undefined;

/* ---------- Bridge ---------- */

export interface BridgeInfo {
  baseUrl: string;
  token: string;
  port: number;
}

/* ---------- Devices and media ---------- */

export type DeviceKind = 'iphone' | 'volume' | 'android_adb' | 'android_mtp' | 'local_folder';

export type DeviceProtocol =
  | 'AFC + ImageCaptureCore'
  | 'AFC (USB)'
  | 'macOS Volume'
  | 'Linux Volume'
  | 'Windows Volume'
  | 'ADB'
  | 'MTP (Plug & Play)'
  | 'Local Folder'
  | (string & {});

export type DeviceStatus = 'ready' | 'locked' | 'mtp_fallback' | 'disconnected' | 'error';

export interface DeviceInfo {
  id: string;
  name: string;
  kind: DeviceKind;
  protocol: DeviceProtocol;
  status: DeviceStatus;
  statusMessage?: Maybe<string>;
  mountPath?: Maybe<string>;
  itemCount?: Maybe<number>;
  totalBytes?: Maybe<number>;
  readOnly: boolean;
}

export type MediaKind = 'photo' | 'video' | 'audio' | 'other';
export type MediaOrientation = 'vertical' | 'horizontal' | 'square';

export interface MediaItem {
  id: string;
  deviceId: string;
  relativePath: string;
  folderPath: string;
  filename: string;
  kind: MediaKind;
  ext: string;
  mimeType: string;
  sizeBytes: number;
  createdAt?: Maybe<string>;
  modifiedAt?: Maybe<string>;
  durationSec?: Maybe<number>;
  width?: Maybe<number>;
  height?: Maybe<number>;
  fps?: Maybe<number>;
  codec?: Maybe<string>;
  orientation?: Maybe<MediaOrientation>;
  is4k?: Maybe<boolean>;
  thumbUrl: string;
  streamUrl: string;
}

export interface FolderNode {
  name: string;
  path: string;
  /** Counts and bytes include nested folders. */
  itemCount: number;
  totalBytes?: number;
  children: FolderNode[];
}

/* ---------- .mosaic/selection.json ---------- */

export interface HighlightRange {
  startSec: number;
  endSec: number;
  label?: Maybe<string>;
}

export type SelectionStatus = 'ai_pick' | 'approved' | 'added_by_user' | 'removed_by_user';

export interface SelectionItem {
  mediaId: string;
  deviceId: string;
  relativePath: string;
  filename: string;
  kind: MediaKind;
  durationSec?: Maybe<number>;
  sizeBytes: number;
  status: SelectionStatus;
  role?: Maybe<string>;
  reason?: Maybe<string>;
  userNote?: Maybe<string>;
  order: number;
  highlights: HighlightRange[];
  pulledLocalPath?: Maybe<string>;
  sha256?: Maybe<string>;
}

export interface SelectionFile {
  version: number;
  updatedAt: string;
  updatedBy: 'agent' | 'user';
  coveragePercent?: Maybe<number>;
  skippedSegments?: Maybe<number>;
  items: SelectionItem[];
}

/* ---------- .mosaic/status.json ---------- */

export type AgentState =
  | 'idle'
  | 'analyzing'
  | 'pulling'
  | 'rendering'
  | 'cleaning'
  | 'completed'
  | 'error';

export interface CoverageEntry {
  filename: string;
  deviceId?: Maybe<string>;
  relativePath?: Maybe<string>;
  durationSec?: Maybe<number>;
  percentScanned: number;
  keyframes: boolean;
  audioWav: boolean;
  reinspectedRanges: string[];
}

export interface AgentLogEntry {
  time: string;
  command: string;
}

export interface StatusFile {
  state: AgentState;
  agentName?: Maybe<string>;
  phase?: Maybe<string>;
  message?: Maybe<string>;
  currentClip?: Maybe<string>;
  processedClips: number;
  totalClips: number;
  progressPercent: number;
  coveragePercent?: Maybe<number>;
  skippedSegments?: Maybe<number>;
  tempCacheBytes: number;
  tempClearedAt?: Maybe<string>;
  updatedAt: string;
  coverage: CoverageEntry[];
  recentLogs: AgentLogEntry[];
}

/* ---------- Storage ---------- */

export interface StorageEntry {
  name: string;
  relativePath: string;
  bytes: number;
  kind: 'file' | 'dir';
  category: string;
  modifiedAt?: Maybe<string>;
  streamUrl?: Maybe<string>;
}

export interface ThumbnailCacheInfo {
  path: string;
  bytes: number;
  capBytes: number;
  itemCount: number;
}

export interface StorageBucketInfo {
  path: string;
  bytes: number;
  itemCount: number;
  entries: StorageEntry[];
}

export interface StorageInventory {
  workspacePath?: Maybe<string>;
  totalLocalBytes: number;
  thumbnailCache: ThumbnailCacheInfo;
  tempCache: StorageBucketInfo;
  selectedMedia: StorageBucketInfo;
  outputs: StorageBucketInfo;
  stateFilesBytes: number;
  lastCleanedAt?: Maybe<string>;
}

/** Buckets accepted by `clear_storage_bucket`. */
export type StorageBucket =
  | 'thumbnail_cache'
  | 'temp_cache'
  | 'selected_media'
  | 'outputs'
  | 'all_local';

/** Buckets whose individual entries can be deleted with `delete_storage_entry`. */
export type StorageEntryBucket = Extract<
  StorageBucket,
  'temp_cache' | 'selected_media' | 'outputs'
>;

/* ---------- Outputs ---------- */

export interface OutputFile {
  name: string;
  path: string;
  sizeBytes: number;
  durationSec?: Maybe<number>;
  width?: Maybe<number>;
  height?: Maybe<number>;
  fps?: Maybe<number>;
  codec?: Maybe<string>;
  aspect: '9:16' | '16:9' | 'other';
  modifiedAt: string;
  streamUrl: string;
}

/* ---------- Health ---------- */

export type HealthCheckId =
  | 'ffmpeg'
  | 'pymobiledevice3'
  | 'iccore'
  | 'adb'
  | 'libmtp'
  | 'volumes'
  | 'bridge'
  | 'usbmuxd'
  | 'photo_tools'
  | 'editing_tools'
  | (string & {});

export interface HealthCheckItem {
  id: HealthCheckId;
  name: string;
  detail: string;
  subtext?: Maybe<string>;
  required: boolean;
  status: 'ready' | 'optional_missing' | 'action_needed';
  installCommand?: Maybe<string>;
  path?: Maybe<string>;
}

export interface SystemSummary {
  arch: string;
  os?: 'macos' | 'linux' | 'windows' | (string & {});
  osVersion: string;
  mode?: 'desktop' | 'headless' | (string & {});
  ramMb: number;
  bridgeUrl: string;
  bridgeLatencyMs: number;
  workspaceFilesReady: boolean;
}

export interface HealthReport {
  checkedAt: string;
  requiredReady: number;
  requiredTotal: number;
  overallReady: number;
  overallTotal: number;
  systemSummary: SystemSummary;
  checks: HealthCheckItem[];
}

/* ---------- Settings ---------- */

export type ThemePreset = 'dark-pure' | 'dark-carbon' | 'light-pure' | 'light-paper';

export interface AppSettings {
  theme: ThemePreset;
  matchSystemAppearance: boolean;
  alwaysShowDurations: boolean;
  thumbnailCacheCapMb: number;
  autoClearTempAfterRender: boolean;
  autoClearTempOnQuit: boolean;
  tempWarningGb: number;
  defaultWorkspaceDir: string;
  /** Agent proposals are approved as they are written, so agents do not wait for a review. */
  autoApprove: boolean;
}

/* ---------- Workspaces and pulls ----------
 * ARCHITECTURE.md names these types without listing their fields. They mirror src-tauri/src/models.rs.
 */

export interface WorkspaceInfo {
  name: string;
  path: string;
  createdAt?: Maybe<string>;
}

export interface WorkspaceSummary {
  name: string;
  path: string;
  lastOpenedAt?: Maybe<string>;
  pickCount?: Maybe<number>;
  outputCount?: Maybe<number>;
}

export interface PulledFile {
  mediaId: string;
  filename: string;
  localPath: string;
  bytes: number;
  sha256: string;
}

export interface PullFailure {
  mediaId: string;
  filename: string;
  error: string;
}

export interface PullResult {
  pulled: PulledFile[];
  failed: PullFailure[];
  totalBytes: number;
}

/* ---------- UI ---------- */

export type ActiveView =
  | 'welcome'
  | 'library'
  | 'ai-picks'
  | 'selected'
  | 'outputs'
  | 'storage'
  | 'agent'
  | 'health'
  | 'settings';

export type BrowseMode = 'all' | 'folders';
