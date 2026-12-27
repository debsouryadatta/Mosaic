import {
  AudioLines,
  File,
  Film,
  Folder,
  FolderOpen,
  Image,
  Images,
  Lock,
  Play,
  RefreshCw,
  Smartphone,
  Trash2,
  type LucideIcon,
} from 'lucide-react';
import { useEffect, useMemo, useState, type ReactNode } from 'react';
import { formatBytes, formatRelativeTime } from '../../lib/format';
import { selectPlatform, useMosaicStore } from '../../store/useMosaicStore';
import type {
  StorageBucket,
  StorageBucketInfo,
  StorageEntry,
  StorageEntryBucket,
  StorageInventory,
} from '../../types/mosaic';
import {
  OUTPUT_FOLDER,
  PULLED_FOLDER,
  TEMP_FOLDER,
  entryPath,
  listLocalCopies,
  openOutput,
} from '../common/actions';
import { ConfirmBar, ConfirmButton, formatCount } from '../common/ui';

/** Buckets that hold work the user cannot get back from a cache. */
type PermanentBucket = Extract<StorageBucket, 'selected_media' | 'outputs' | 'all_local'>;

/* ---------- Cleanup actions ---------- */

/** One cleanup at a time, so a slow delete cannot overlap with the next click. */
function useCleanup() {
  const [busy, setBusy] = useState(false);
  const { clearStorageBucket, deleteStorageEntry, showToast } = useMosaicStore((s) => ({
    clearStorageBucket: s.clearStorageBucket,
    deleteStorageEntry: s.deleteStorageEntry,
    showToast: s.showToast,
  }));

  const run = async (action: () => Promise<boolean>, message: string): Promise<boolean> => {
    setBusy(true);
    const done = await action();
    setBusy(false);
    if (done) showToast(message);
    return done;
  };

  return {
    busy,
    clear: (bucket: StorageBucket, bytes: number) =>
      run(() => clearStorageBucket(bucket), `${formatBytes(bytes)} freed on this computer.`),
    remove: (bucket: StorageEntryBucket, entry: StorageEntry) =>
      run(
        () => deleteStorageEntry(bucket, entry.relativePath),
        `${entry.name} deleted. ${formatBytes(entry.bytes)} freed.`,
      ),
  };
}

type Cleanup = ReturnType<typeof useCleanup>;

/* ---------- Files ---------- */

const CATEGORY_LABELS: Record<string, string> = {
  frames: 'Extracted frames',
  audio: 'Audio tracks',
  mtp_preview: 'Android preview buffer',
};

const CATEGORY_ICONS: Record<string, LucideIcon> = {
  frames: Images,
  audio: AudioLines,
  mtp_preview: Smartphone,
};

function entryIcon(entry: StorageEntry): LucideIcon {
  const byCategory = CATEGORY_ICONS[entry.category];
  if (byCategory) return byCategory;
  if (entry.kind === 'dir') return Folder;
  if (/\.(mov|mp4|m4v|webm|mkv|avi)$/i.test(entry.name)) return Film;
  if (/\.(heic|heif|jpe?g|png|webp|gif|tiff?|dng)$/i.test(entry.name)) return Image;
  return File;
}

const COLLAPSED_ROWS = 5;

interface EntryListProps {
  bucketId: StorageEntryBucket;
  bucket: StorageBucketInfo;
  cleanup: Cleanup;
  /** Ask for a second click before a delete. */
  confirmDelete: boolean;
  /** Returns null when the entry cannot be played. */
  getPlay?: (entry: StorageEntry) => (() => void) | null;
}

function EntryList({ bucketId, bucket, cleanup, confirmDelete, getPlay }: EntryListProps) {
  const [showAll, setShowAll] = useState(false);
  const revealInFinder = useMosaicStore((s) => s.revealInFinder);
  const { fileManager, revealLabel } = useMosaicStore(selectPlatform);
  const { entries } = bucket;
  const visible = showAll ? entries : entries.slice(0, COLLAPSED_ROWS);
  const hidden = entries.length - COLLAPSED_ROWS;

  return (
    <>
      <ul>
        {visible.map((entry) => {
          const Icon = entryIcon(entry);
          const play = getPlay?.(entry);
          const detail = [CATEGORY_LABELS[entry.category], formatRelativeTime(entry.modifiedAt)]
            .filter(Boolean)
            .join(' · ');
          const deleteProps = {
            className: 'btn-icon storage-delete',
            disabled: cleanup.busy,
          };
          const remove = () => void cleanup.remove(bucketId, entry);
          return (
            <li key={entry.relativePath} className="storage-entry">
              <Icon size={16} />
              <span className="storage-name truncate" title={entry.relativePath}>
                {entry.name}
                {entry.kind === 'dir' && '/'}
              </span>
              <span className="text-secondary text-sm truncate">{detail}</span>
              <span className="storage-size">{formatBytes(entry.bytes)}</span>
              <span className="storage-actions">
                {play && (
                  <button
                    type="button"
                    className="btn-icon"
                    aria-label={`Play ${entry.name}`}
                    title="Play"
                    onClick={play}
                  >
                    <Play size={14} />
                  </button>
                )}
                <button
                  type="button"
                  className="btn-icon"
                  aria-label={`Show ${entry.name} in ${fileManager}`}
                  title={revealLabel}
                  onClick={() => void revealInFinder(entryPath(bucket, entry))}
                >
                  <FolderOpen size={14} />
                </button>
                {confirmDelete ? (
                  <ConfirmButton
                    {...deleteProps}
                    label="Delete"
                    icon={<Trash2 size={14} />}
                    description={`Delete ${entry.name}`}
                    onConfirm={remove}
                  />
                ) : (
                  <button
                    type="button"
                    {...deleteProps}
                    aria-label={`Delete ${entry.name}`}
                    title="Delete"
                    onClick={remove}
                  >
                    <Trash2 size={14} />
                  </button>
                )}
              </span>
            </li>
          );
        })}
      </ul>
      {hidden > 0 && (
        <button
          type="button"
          className="storage-more"
          aria-expanded={showAll}
          onClick={() => setShowAll(!showAll)}
        >
          {showAll ? 'Show fewer' : `Show ${hidden} more`}
        </button>
      )}
    </>
  );
}

/* ---------- Cards ---------- */

interface CardProps {
  title: string;
  folder?: string;
  detail: ReactNode;
  actions: ReactNode;
  children?: ReactNode;
}

function Card({ title, folder, detail, actions, children }: CardProps) {
  return (
    <section className="group storage-card" aria-label={title}>
      <div className="storage-card-header">
        <div className="storage-card-text">
          <h3 className="group-row-title">
            {title}
            {folder && <code className="mono text-secondary">{folder}</code>}
          </h3>
          <p className="group-row-detail">{detail}</p>
        </div>
        <div className="page-actions">{actions}</div>
      </div>
      {children}
    </section>
  );
}

function ThumbnailCard({ storage, cleanup }: { storage: StorageInventory; cleanup: Cleanup }) {
  const { bytes, capBytes, itemCount } = storage.thumbnailCache;
  const percent = capBytes > 0 ? Math.min(100, (bytes / capBytes) * 100) : 0;
  return (
    <Card
      title="Thumbnail Cache"
      detail={`${formatBytes(bytes)} / ${formatBytes(capBytes)} cap · ${formatCount(itemCount, 'cached thumbnail')}`}
      actions={
        <button
          type="button"
          className="btn"
          disabled={cleanup.busy || bytes === 0}
          onClick={() => void cleanup.clear('thumbnail_cache', bytes)}
        >
          Clear Cache
        </button>
      }
    >
      <div
        className="progress storage-cap"
        role="meter"
        aria-label="Thumbnail cache used"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(percent)}
      >
        <span style={{ width: `${percent}%` }} />
      </div>
    </Card>
  );
}

function TempCard({ storage, cleanup }: { storage: StorageInventory; cleanup: Cleanup }) {
  const { autoClear, setActiveView, revealInFinder } = useMosaicStore((s) => ({
    autoClear: s.settings.autoClearTempAfterRender,
    setActiveView: s.setActiveView,
    revealInFinder: s.revealInFinder,
  }));
  const { revealLabel } = useMosaicStore(selectPlatform);
  const { tempCache } = storage;
  return (
    <Card
      title="Temporary Analysis Data"
      folder={TEMP_FOLDER}
      detail={
        <>
          {formatBytes(tempCache.bytes)} · {formatCount(tempCache.itemCount, 'item')} ·{' '}
          <button
            type="button"
            className="link-quiet"
            title="Change in Settings"
            onClick={() => setActiveView('settings')}
          >
            Auto-clears after render: {autoClear ? 'On' : 'Off'}
          </button>
        </>
      }
      actions={
        <>
          <button
            type="button"
            className="btn-quiet"
            disabled={!tempCache.path}
            onClick={() => void revealInFinder(tempCache.path)}
          >
            {revealLabel}
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={cleanup.busy || tempCache.bytes === 0}
            onClick={() => void cleanup.clear('temp_cache', tempCache.bytes)}
          >
            Clear Temporary Data
          </button>
        </>
      }
    >
      {tempCache.entries.length > 0 ? (
        <EntryList
          bucketId="temp_cache"
          bucket={tempCache}
          cleanup={cleanup}
          confirmDelete={false}
        />
      ) : (
        <p className="storage-empty">
          Nothing here. Frames and audio appear while your agent works.
        </p>
      )}
    </Card>
  );
}

interface PermanentCardProps {
  title: string;
  folder: string;
  bucketId: Extract<StorageEntryBucket, PermanentBucket>;
  bucket: StorageBucketInfo;
  noun: string;
  emptyText: string;
  clearLabel: string;
  warning: string;
  cleanup: Cleanup;
  confirming: boolean;
  onConfirming: (bucket: PermanentBucket | null) => void;
  getPlay: EntryListProps['getPlay'];
}

function PermanentCard({
  title,
  folder,
  bucketId,
  bucket,
  noun,
  emptyText,
  clearLabel,
  warning,
  cleanup,
  confirming,
  onConfirming,
  getPlay,
}: PermanentCardProps) {
  const count = formatCount(bucket.itemCount, noun);
  return (
    <Card
      title={title}
      folder={folder}
      detail={`${formatBytes(bucket.bytes)} · ${count}`}
      actions={
        <button
          type="button"
          className="btn"
          disabled={cleanup.busy || confirming || bucket.entries.length === 0}
          onClick={() => onConfirming(bucketId)}
        >
          {clearLabel}
        </button>
      }
    >
      {confirming && (
        <ConfirmBar
          title={`Delete ${count}?`}
          confirmLabel={`Delete ${formatBytes(bucket.bytes)}`}
          busy={cleanup.busy}
          onCancel={() => onConfirming(null)}
          onConfirm={async () => {
            await cleanup.clear(bucketId, bucket.bytes);
            onConfirming(null);
          }}
        >
          {warning}
        </ConfirmBar>
      )}
      {bucket.entries.length > 0 ? (
        <EntryList
          bucketId={bucketId}
          bucket={bucket}
          cleanup={cleanup}
          confirmDelete
          getPlay={getPlay}
        />
      ) : (
        <p className="storage-empty">{emptyText}</p>
      )}
    </Card>
  );
}

/* ---------- Summary ---------- */

function Summary({ storage }: { storage: StorageInventory }) {
  const segments = [
    { label: 'Thumbnail Cache', bytes: storage.thumbnailCache.bytes, tone: 'tone-hollow' },
    { label: 'Temporary Data', bytes: storage.tempCache.bytes, tone: 'tone-3' },
    { label: 'Copied Originals', bytes: storage.selectedMedia.bytes, tone: 'tone-2' },
    { label: 'Rendered Outputs', bytes: storage.outputs.bytes, tone: 'tone-1' },
  ];
  const total = segments.reduce((sum, { bytes }) => sum + bytes, 0);

  return (
    <>
      <div
        className="progress storage-meter"
        role="img"
        aria-label={segments.map(({ label, bytes }) => `${label} ${formatBytes(bytes)}`).join(', ')}
      >
        {segments.map(
          ({ label, bytes, tone }) =>
            bytes > 0 && (
              <span
                key={label}
                className={`storage-segment ${tone}`}
                title={`${label} · ${formatBytes(bytes)}`}
                style={{ width: `${(bytes / total) * 100}%` }}
              />
            ),
        )}
      </div>
      <ul className="legend">
        {segments.map(({ label, bytes, tone }) => (
          <li key={label}>
            <span className={`legend-swatch ${tone}`} />
            {label} <span className="legend-value">{formatBytes(bytes)}</span>
          </li>
        ))}
      </ul>
    </>
  );
}

/* ---------- View ---------- */

export function StorageView() {
  const { storage, selection, library, bridge, refreshStorage, openPreview } = useMosaicStore(
    (s) => ({
      storage: s.storage,
      selection: s.selection,
      library: s.media,
      bridge: s.bridge,
      refreshStorage: s.refreshStorage,
      openPreview: s.openPreview,
    }),
  );
  const cleanup = useCleanup();
  const [refreshing, setRefreshing] = useState(false);
  const [confirming, setConfirming] = useState<PermanentBucket | null>(null);

  // Events keep this live. The first read covers files that changed while events were off.
  useEffect(() => void refreshStorage(), [refreshStorage]);

  const copies = useMemo(
    () =>
      new Map(
        listLocalCopies({ storage, selection, library, bridge }).map(({ entry, media }) => [
          entry.relativePath,
          media,
        ]),
      ),
    [storage, selection, library, bridge],
  );

  const refresh = async () => {
    setRefreshing(true);
    await refreshStorage();
    setRefreshing(false);
  };

  // Project files such as .mosaic/selection.json are never deleted, so they do not count here.
  const clearable = storage ? storage.totalLocalBytes - storage.stateFilesBytes : 0;
  const cleaned = formatRelativeTime(storage?.lastCleanedAt);

  return (
    <div className="page">
      <div className="storage-page">
        <header className="page-header">
          <div>
            <h1 className="page-title">Storage &amp; Cleanup</h1>
            <p className="page-subtitle storage-badge">
              <Lock size={12} />
              Connected USB devices are never modified
            </p>
          </div>
          <div className="page-actions">
            <button
              type="button"
              className="btn-quiet"
              disabled={refreshing}
              onClick={() => void refresh()}
            >
              <RefreshCw size={13} />
              {refreshing ? 'Refreshing…' : 'Refresh'}
            </button>
            <button
              type="button"
              className="btn"
              disabled={cleanup.busy || confirming === 'all_local' || clearable <= 0}
              onClick={() => setConfirming('all_local')}
            >
              Purge All Local Data
            </button>
          </div>
        </header>

        {storage ? (
          <>
            <div className="storage-hero">
              <p className="storage-total">{formatBytes(storage.totalLocalBytes)}</p>
              <p className="text-secondary">
                used by Mosaic on this computer{cleaned && ` · last cleaned ${cleaned}`}
              </p>
              <Summary storage={storage} />
            </div>

            {confirming === 'all_local' && (
              <div className="group storage-purge">
                <ConfirmBar
                  title="Purge all local data?"
                  confirmLabel={`Delete ${formatBytes(clearable)}`}
                  busy={cleanup.busy}
                  onCancel={() => setConfirming(null)}
                  onConfirm={async () => {
                    await cleanup.clear('all_local', clearable);
                    setConfirming(null);
                  }}
                >
                  This deletes thumbnails, temporary data, {storage.selectedMedia.itemCount} copied
                  originals and {storage.outputs.itemCount} rendered outputs from this computer. Rendered
                  videos cannot be recovered. Your picks, notes and devices stay as they are.
                </ConfirmBar>
              </div>
            )}

            <section className="section">
              <h2 className="section-title">Caches</h2>
              <ThumbnailCard storage={storage} cleanup={cleanup} />
              <TempCard storage={storage} cleanup={cleanup} />
            </section>

            <section className="section">
              <h2 className="section-title">Permanent Project Data</h2>
              <PermanentCard
                title="Copied Originals"
                folder={PULLED_FOLDER}
                bucketId="selected_media"
                bucket={storage.selectedMedia}
                noun="file"
                emptyText="No originals copied yet. Approved picks land here when you pull them."
                clearLabel="Clear All Copied Originals"
                warning="Only the copies on this computer are deleted. The originals on your devices are not touched, and you can pull them again."
                cleanup={cleanup}
                confirming={confirming === 'selected_media'}
                onConfirming={setConfirming}
                getPlay={(entry) => {
                  const media = copies.get(entry.relativePath);
                  return media ? () => openPreview(media) : null;
                }}
              />
              <PermanentCard
                title="Rendered Outputs"
                folder={OUTPUT_FOLDER}
                bucketId="outputs"
                bucket={storage.outputs}
                noun="file"
                emptyText="No renders yet. Finished Reels, Shorts and videos land here."
                clearLabel="Clear All Outputs"
                warning="Finished videos exist only on this computer. This cannot be undone."
                cleanup={cleanup}
                confirming={confirming === 'outputs'}
                onConfirming={setConfirming}
                getPlay={(entry) =>
                  entry.kind === 'file' && /\.(mp4|mov|m4v|webm)$/i.test(entry.name)
                    ? () => openOutput(entryPath(storage.outputs, entry))
                    : null
                }
              />
            </section>
          </>
        ) : (
          <p className="storage-hero text-secondary">
            Storage details are not available yet. Refresh to read them again.
          </p>
        )}
      </div>
    </div>
  );
}
