import { CircleCheck, Film, Play } from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import { formatBytes, formatDuration } from '../../lib/format';
import { buildAgentPrompt } from '../../lib/prompts';
import {
  getMosaicStore,
  isApprovedPick,
  selectPlatform,
  useMosaicStore,
} from '../../store/useMosaicStore';
import type { MediaItem } from '../../types/mosaic';
import { entryPath, listLocalCopies, promptContext, type LocalCopy } from '../common/actions';
import { FileArt, isTimed } from '../common/media';
import { ConfirmButton, CopyButton, Disclosure, formatCount } from '../common/ui';

/* ---------- Card ---------- */

/** Static image only. A photo falls back to the copied file, everything else to artwork. */
function CopyThumb({ media }: { media: MediaItem | null }) {
  const [failures, setFailures] = useState(0);
  const sources = media
    ? [media.thumbUrl, media.kind === 'photo' ? media.streamUrl : ''].filter(Boolean)
    : [];
  const src = sources[failures];
  if (!src) return media ? <FileArt file={media} size="tile" /> : <Film size={22} />;
  return (
    <img
      src={src}
      alt=""
      loading="lazy"
      decoding="async"
      onError={() => setFailures(failures + 1)}
    />
  );
}

interface CopyCardProps {
  copy: LocalCopy;
  shot: number;
  deviceName: string | undefined;
  isActive: boolean;
  onActivate: () => void;
}

function CopyCard({ copy, shot, deviceName, isActive, onActivate }: CopyCardProps) {
  const { entry, pick, media } = copy;
  const [removing, setRemoving] = useState(false);
  const { openPreview, revealInFinder, deleteStorageEntry } = useMosaicStore((s) => ({
    openPreview: s.openPreview,
    revealInFinder: s.revealInFinder,
    deleteStorageEntry: s.deleteStorageEntry,
  }));

  const index = String(shot).padStart(2, '0');
  const seconds = media?.durationSec ?? 0;
  const badge =
    media?.kind === 'photo'
      ? 'Photo'
      : media && isTimed(media.kind) && formatDuration(media.durationSec);
  const play = () => media && openPreview(media);
  const reveal = () => {
    const bucket = getMosaicStore().storage?.selectedMedia;
    if (bucket) void revealInFinder(entryPath(bucket, entry));
  };
  const remove = async () => {
    setRemoving(true);
    await deleteStorageEntry('selected_media', entry.relativePath);
    setRemoving(false);
  };

  return (
    <article className={`media-card ${isActive ? 'is-active' : ''}`}>
      <button
        type="button"
        className="media-tile copy-tile"
        aria-pressed={isActive}
        aria-label={`Shot ${shot}, ${entry.name}`}
        title={[pick?.role, pick?.reason].filter(Boolean).join(' · ') || undefined}
        onClick={onActivate}
        onDoubleClick={play}
      >
        <CopyThumb key={media?.thumbUrl} media={media} />
        <span className="shot-index">{index}</span>
        {badge && <span className="tile-duration">{badge}</span>}
        {seconds > 0 && pick && pick.highlights.length > 0 && (
          <span className="tile-highlights" aria-hidden>
            {pick.highlights.map(({ startSec, endSec }) => (
              <i
                key={`${startSec}-${endSec}`}
                style={{
                  left: `${Math.min(100, (startSec / seconds) * 100)}%`,
                  width: `${Math.min(100, ((endSec - startSec) / seconds) * 100)}%`,
                }}
              />
            ))}
          </span>
        )}
      </button>
      <div className="media-card-title">
        <span className="truncate" title={entry.name}>
          {entry.name}
        </span>
        <span className="copy-size">{formatBytes(entry.bytes)}</span>
      </div>
      <div className="media-card-footer">
        <div className="media-card-caption truncate">
          {[deviceName, pick && !isApprovedPick(pick) ? 'No longer selected' : pick?.sha256 ? 'Verified ✓' : 'Not verified'].filter(Boolean).join(' · ')}
        </div>
        <div className="media-card-actions">
          {media && (
            <button type="button" className="link copy-play" onClick={play}>
              {isTimed(media.kind) && <Play size={11} />}
              {isTimed(media.kind) ? 'Play' : 'View'}
            </button>
          )}
          <button type="button" className="link" onClick={reveal}>
            Reveal
          </button>
          <ConfirmButton
            className="link"
            label="Remove"
            confirmLabel="Remove copy?"
            description={`Remove local copy of ${entry.name}`}
            disabled={removing}
            onConfirm={() => void remove()}
          />
        </div>
      </div>
    </article>
  );
}

/* ---------- Header ---------- */

function PullButton({ pending }: { pending: number }) {
  const { pulling, busy, status, approved, pullApproved } = useMosaicStore((s) => ({
    pulling: s.pulling,
    busy: s.approvingAll || s.openingWorkspace,
    status: s.agentStatus,
    approved: s.selection?.items.some(isApprovedPick) ?? false,
    pullApproved: s.pullApproved,
  }));
  const progress =
    status?.state === 'pulling' && status.totalClips > 0
      ? `Copying ${Math.min(status.processedClips + 1, status.totalClips)} of ${status.totalClips}…`
      : 'Copying…';

  return (
    <button
      type="button"
      className="btn"
      disabled={busy || pulling || !approved}
      title={approved ? 'Copies approved picks and verifies each one' : 'Approve a clip first'}
      onClick={() => void pullApproved()}
    >
      {pulling ? progress : pending > 0 ? `Pull Approved (${pending})` : 'Pull Approved'}
    </button>
  );
}

const copyRenderPrompt = () =>
  buildAgentPrompt('render_picks', promptContext(getMosaicStore()));

/* ---------- View ---------- */

export function SelectedView() {
  const { storage, selection, library, bridge, devices, workspace, revealInFinder, setActiveView } =
    useMosaicStore((s) => ({
      storage: s.storage,
      selection: s.selection,
      library: s.media,
      bridge: s.bridge,
      devices: s.devices,
      workspace: s.workspace,
      revealInFinder: s.revealInFinder,
      setActiveView: s.setActiveView,
    }));
  const { revealLabel } = useMosaicStore(selectPlatform);
  const [active, setActive] = useState<string | null>(null);

  const copies = useMemo(
    () => listLocalCopies({ storage, selection, library, bridge }),
    [storage, selection, library, bridge],
  );

  useEffect(() => {
    if (active && !copies.some(({ entry }) => entry.relativePath === active)) setActive(null);
  }, [active, copies]);

  const copiedIds = new Set(copies.map(({ pick }) => pick?.mediaId));
  const selected = (selection?.items ?? []).filter(isApprovedPick);
  const pending = selected.filter((item) => !copiedIds.has(item.mediaId)).sort((a, b) => a.order - b.order);
  const copied = selected.length - pending.length;
  const stats = [
    `${copied} of ${selected.length} selected files copied`,
    `${formatBytes(storage?.selectedMedia.bytes)} local`,
  ];

  return (
    <div className="page">
      <header className="page-header copy-header">
        <div>
          <h1 className="page-title">Selected Media</h1>
          <p className="page-subtitle">{stats.join(' · ')}</p>
        </div>
        <div className="page-actions">
          <button
            type="button"
            className="btn-quiet"
            disabled={!storage?.selectedMedia.path}
            onClick={() => storage && void revealInFinder(storage.selectedMedia.path)}
          >
            {revealLabel}
          </button>
          <PullButton pending={pending.length} />
          <CopyButton
            className="btn btn-primary"
            disabled={!workspace || !selection?.items.some(isApprovedPick)}
            getText={copyRenderPrompt}
          >
            Copy Render Prompt
          </CopyButton>
        </div>
      </header>

      {selected.length > 0 && (
        <div
          className="copy-scale"
          role="progressbar"
          aria-label="Selected files copied"
          aria-valuenow={copied}
          aria-valuemin={0}
          aria-valuemax={selected.length}
        >
          {copied > 0 && <span style={{ width: `${(100 * copied) / selected.length}%` }} />}
        </div>
      )}

      {pending.length > 0 && (
        <section className="section">
          <Disclosure label={`${formatCount(pending.length, 'selected file')} awaiting copy`}>
            <ul className="pending-copies">
              {pending.map((item) => (
                <li key={item.mediaId} title={item.relativePath}>
                  <span className="truncate">{[item.role, item.filename].filter(Boolean).join(' · ')}</span>
                  <span className="text-secondary tabular">{formatBytes(item.sizeBytes)}</span>
                </li>
              ))}
            </ul>
          </Disclosure>
        </section>
      )}

      {copies.length > 0 ? (
        <div className="card-grid copy-grid">
          {copies.map((copy, index) => (
            <CopyCard
              key={copy.entry.relativePath}
              copy={copy}
              shot={index + 1}
              deviceName={devices.find(({ id }) => id === copy.pick?.deviceId)?.name}
              isActive={active === copy.entry.relativePath}
              onActivate={() =>
                setActive(active === copy.entry.relativePath ? null : copy.entry.relativePath)
              }
            />
          ))}
        </div>
      ) : (
        <div className="empty-state copy-empty">
          <CircleCheck size={36} />
          <h2 className="empty-title">Nothing copied yet</h2>
          <p className="empty-text">
            {pending.length > 0
              ? 'Choose Pull Approved to copy and verify the selected originals on this computer.'
              : 'In AI Picks, approve individual picks or choose Approve All. You can then copy them here.'}
          </p>
          <button type="button" className="btn" onClick={() => setActiveView('ai-picks')}>
            Review AI Picks
          </button>
        </div>
      )}
    </div>
  );
}
