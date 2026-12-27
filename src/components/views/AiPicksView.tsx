import { Check, CheckCheck, Maximize2, Pause, Play, Sparkle, X } from 'lucide-react';
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent,
  type RefObject,
  type SyntheticEvent,
} from 'react';
import { formatDuration, formatTimeRange } from '../../lib/format';
import { buildAgentPrompt } from '../../lib/prompts';
import {
  getMosaicStore,
  isApprovedPick,
  selectPickCounts,
  useMosaicStore,
  type PickAction,
  type PickCounts,
} from '../../store/useMosaicStore';
import '../../styles/views-a.css';
import type {
  BridgeInfo,
  DeviceInfo,
  HighlightRange,
  MediaItem,
  SelectionItem,
  SelectionStatus,
} from '../../types/mosaic';
import { promptContext, pulledEntryPath } from '../common/actions';
import { AutoApproveToggle, CopyButton } from '../common/ui';
import { FileArt, Thumb, Waveform, formatTag, isTimed, isVisual } from '../common/media';
import { releaseMedia } from '../common/player';

/* ---------- Review decisions, shared with the library ---------- */

export const STATUS_LABELS: Record<SelectionStatus, string> = {
  ai_pick: 'AI Pick',
  approved: 'Approved',
  added_by_user: 'Added',
  removed_by_user: 'Removed',
};

/** The agent explains its picks. Clips the user adds have no role, reason or highlights. */
const isFromAgent = (item: SelectionItem) =>
  Boolean(item.role || item.reason || item.highlights.length > 0);

/** What the Approve button does next. Pressing it on an approved clip takes the approval back. */
export function approveAction(item: SelectionItem | undefined): PickAction {
  if (!item) return { type: 'add' };
  if (isApprovedPick(item)) return { type: isFromAgent(item) ? 'reset' : 'remove' };
  return { type: item.status === 'ai_pick' || isFromAgent(item) ? 'approve' : 'add' };
}

/** What the Remove button does next. On a removed clip it restores the earlier state. */
export function removeAction(item: SelectionItem): PickAction {
  if (item.status !== 'removed_by_user') return { type: 'remove' };
  return { type: isFromAgent(item) ? 'reset' : 'add' };
}

/* ---------- Media behind a pick ---------- */

interface PickMedia {
  media: MediaItem;
  /** False when neither the device nor a copied file can play the clip right now. */
  isPlayable: boolean;
}

const encodePath = (path: string) => path.split('/').map(encodeURIComponent).join('/');

/**
 * Picks can live on any device, but the store only holds media for the active one. The loopback
 * routes in ARCHITECTURE.md section 5 are enough to rebuild the rest.
 */
export function resolvePickMedia(
  item: SelectionItem,
  library: Map<string, MediaItem>,
  devices: DeviceInfo[],
  bridge: BridgeInfo | null,
): PickMedia {
  const isConnected = devices.some(
    ({ id, status }) =>
      id === item.deviceId && (status === 'ready' || status === 'mtp_fallback'),
  );
  const known = library.get(item.mediaId);
  if (known && isConnected) return { media: known, isPlayable: true };

  const url = (path: string, query = '') =>
    bridge ? `${bridge.baseUrl}${path}?${query}token=${encodeURIComponent(bridge.token)}` : '';
  const devicePath = `${encodeURIComponent(item.deviceId)}/${encodePath(item.relativePath)}`;
  const copied = pulledEntryPath(item);
  const useCopy = !isConnected && !!copied;

  return {
    isPlayable: bridge !== null && (isConnected || useCopy),
    media: {
      id: item.mediaId,
      deviceId: item.deviceId,
      relativePath: item.relativePath,
      folderPath: item.relativePath.split('/').slice(0, -1).join('/'),
      filename: item.filename,
      kind: item.kind,
      ext: item.filename.split('.').pop()?.toLowerCase() ?? '',
      mimeType: '',
      sizeBytes: item.sizeBytes,
      durationSec: item.durationSec,
      thumbUrl: isVisual(item.kind) ? url(`/thumb/${devicePath}`) : '',
      streamUrl: useCopy
        ? url('/local/file', `bucket=selected_media&path=${encodeURIComponent(copied)}&`)
        : url(`/media/${devicePath}`),
    },
  };
}

/* ---------- Mini player ---------- */

function seekAndPlay(element: HTMLMediaElement | null, time: number): void {
  if (!element) return;
  if (element.readyState >= HTMLMediaElement.HAVE_METADATA) element.currentTime = time;
  else {
    element.addEventListener('loadedmetadata', () => (element.currentTime = time), { once: true });
  }
  // Rejects when the clip is switched before playback starts.
  element.play().catch(() => {});
}

interface MiniPlayerProps {
  media: MediaItem;
  highlights: HighlightRange[];
  mediaRef: RefObject<HTMLMediaElement | null>;
}

/** Mount this only while the preview theater is closed: one decoder at a time. */
function MiniPlayer({ media, highlights, mediaRef }: MiniPlayerProps) {
  const [time, setTime] = useState(0);
  const [playing, setPlaying] = useState(false);
  const [failed, setFailed] = useState(false);
  const [duration, setDuration] = useState(media.durationSec ?? 0);
  const { isMtp, openPreview } = useMosaicStore((s) => ({
    isMtp: s.devices.some(
      ({ id, status }) => id === media.deviceId && status === 'mtp_fallback',
    ),
    openPreview: s.openPreview,
  }));
  const { streamUrl } = media;

  // The source is set here, not in JSX, because the cleanup removes it and React would not put it
  // back when StrictMode runs the effect twice.
  useEffect(() => {
    const element = mediaRef.current;
    if (!element) return;
    element.src = streamUrl;
    return () => releaseMedia(element);
  }, [streamUrl, mediaRef]);

  const attach = useCallback(
    (element: HTMLMediaElement | null) => {
      mediaRef.current = element;
    },
    [mediaRef],
  );

  const seek = (next: number) => {
    const element = mediaRef.current;
    if (!element || duration <= 0) return;
    element.currentTime = Math.min(duration, Math.max(0, next));
    setTime(element.currentTime);
  };

  const seekToPointer = (event: PointerEvent<HTMLDivElement>) => {
    const { left, width } = event.currentTarget.getBoundingClientRect();
    seek(((event.clientX - left) / width) * duration);
  };

  const onTimelineKey = (event: KeyboardEvent) => {
    const step = { ArrowLeft: -5, ArrowRight: 5 }[event.key];
    if (!step) return;
    event.preventDefault();
    seek(time + step);
  };

  const toggle = () => {
    const element = mediaRef.current;
    if (!element) return;
    if (element.paused) element.play().catch(() => {});
    else element.pause();
  };

  const mediaProps = {
    ref: attach,
    // Over MTP any read buffers the whole clip, so wait until the user presses play.
    preload: isMtp ? 'none' : 'metadata',
    onPlay: () => setPlaying(true),
    onPause: () => setPlaying(false),
    onTimeUpdate: (event: SyntheticEvent<HTMLMediaElement>) =>
      setTime(event.currentTarget.currentTime),
    onLoadedMetadata: (event: SyntheticEvent<HTMLMediaElement>) => {
      setFailed(false);
      if (Number.isFinite(event.currentTarget.duration)) {
        setDuration(event.currentTarget.duration);
      }
    },
    onError: () => setFailed(true),
  };

  const percent = (seconds: number) =>
    duration > 0 ? Math.min(100, Math.max(0, (seconds / duration) * 100)) : 0;

  return (
    <div className="mini-player">
      <div className="video-stage" onDoubleClick={() => openPreview(media, time)}>
        {media.kind === 'audio' ? (
          <>
            <Waveform seed={media.filename} playing={playing} />
            <audio {...mediaProps} />
          </>
        ) : (
          <video
            {...mediaProps}
            poster={media.thumbUrl || undefined}
            playsInline
            onClick={toggle}
          />
        )}
        {failed && <p className="stage-message">This clip could not be played.</p>}
      </div>
      <div className="mini-transport">
        <button
          type="button"
          className="btn-icon"
          aria-label={playing ? 'Pause' : 'Play'}
          onClick={toggle}
        >
          {playing ? <Pause size={15} /> : <Play size={15} />}
        </button>
        <div
          className="timeline"
          role="slider"
          tabIndex={0}
          aria-label="Playback position"
          aria-valuemin={0}
          aria-valuemax={Math.round(duration)}
          aria-valuenow={Math.round(time)}
          aria-valuetext={formatDuration(time)}
          onKeyDown={onTimelineKey}
          onPointerDown={(event) => {
            event.currentTarget.setPointerCapture(event.pointerId);
            seekToPointer(event);
          }}
          onPointerMove={(event) => {
            if (event.currentTarget.hasPointerCapture(event.pointerId)) seekToPointer(event);
          }}
        >
          {highlights.map(({ startSec, endSec }) => (
            <div
              key={`${startSec}-${endSec}`}
              className="timeline-highlight"
              style={{
                left: `${percent(startSec)}%`,
                width: `${percent(endSec) - percent(startSec)}%`,
              }}
            />
          ))}
          <div className="timeline-playhead" style={{ left: `${percent(time)}%` }} />
        </div>
        <span className="tabular">
          {formatDuration(time)} / {formatDuration(duration)}
        </span>
        <button
          type="button"
          className="btn-icon"
          aria-label="Open Live Preview"
          title="Open Live Preview"
          onClick={() => openPreview(media, time)}
        >
          <Maximize2 size={14} />
        </button>
      </div>
    </div>
  );
}

function FileStage({ media }: { media: MediaItem }) {
  const openPreview = useMosaicStore((s) => s.openPreview);
  return (
    <div className="video-stage" onDoubleClick={() => openPreview(media)}>
      <FileArt file={media} size="stage" />
      <button type="button" className="btn stage-open" onClick={() => openPreview(media)}>
        Open Preview
      </button>
    </div>
  );
}

function PhotoStage({ media }: { media: MediaItem }) {
  // The thumbnail also covers formats the web view cannot decode, such as RAW.
  const [useThumb, setUseThumb] = useState(false);
  const openPreview = useMosaicStore((s) => s.openPreview);
  return (
    <div className="video-stage" onDoubleClick={() => openPreview(media)}>
      <img
        src={(useThumb ? media.thumbUrl : media.streamUrl) || undefined}
        alt={media.filename}
        decoding="async"
        onError={() => setUseThumb(true)}
      />
    </div>
  );
}

/* ---------- Focus stage ---------- */

const NOTE_SAVE_DELAY = 600;

/** Saves while typing. Mount with `key={mediaId}` so a pending note is never saved to another clip. */
function NoteField({ item }: { item: SelectionItem }) {
  const updatePickStatus = useMosaicStore((s) => s.updatePickStatus);
  /** `null` shows the saved note, so notes written by the agent appear live. */
  const [draft, setDraft] = useState<string | null>(null);
  const pending = useRef<{ note: string; timer: ReturnType<typeof setTimeout> } | null>(null);
  const { mediaId } = item;

  const flush = () => {
    if (!pending.current) return;
    const { note, timer } = pending.current;
    clearTimeout(timer);
    pending.current = null;
    void updatePickStatus(mediaId, { type: 'note', note });
  };

  const flushOnUnmount = useRef(flush);
  useEffect(() => () => flushOnUnmount.current(), []);

  return (
    <input
      className="input"
      aria-label="Note for the agent"
      placeholder="Add a note for the agent"
      value={draft ?? item.userNote ?? ''}
      onChange={(event) => {
        const note = event.target.value;
        setDraft(note);
        clearTimeout(pending.current?.timer);
        pending.current = { note, timer: setTimeout(flush, NOTE_SAVE_DELAY) };
      }}
      onKeyDown={(event) => {
        if (event.key === 'Enter') event.currentTarget.blur();
      }}
      onBlur={() => {
        flush();
        setDraft(null);
      }}
    />
  );
}

function PickDetail({ item, media, isPlayable }: PickMedia & { item: SelectionItem }) {
  const mediaRef = useRef<HTMLMediaElement | null>(null);
  const { theaterOpen, updatePickStatus } = useMosaicStore((s) => ({
    theaterOpen: s.previewMedia !== null,
    updatePickStatus: s.updatePickStatus,
  }));

  let stage;
  if (!isPlayable || theaterOpen) {
    stage = (
      <div className="video-stage">
        <Thumb media={media} size="stage" />
        {!isPlayable && (
          <p className="stage-message">Connect the device this {isTimed(item.kind) ? 'clip is on to play it' : 'file is on to open it'}.</p>
        )}
      </div>
    );
  } else if (isTimed(item.kind)) {
    stage = (
      <MiniPlayer
        key={media.streamUrl}
        media={media}
        highlights={item.highlights}
        mediaRef={mediaRef}
      />
    );
  } else if (item.kind === 'other') {
    stage = <FileStage media={media} />;
  } else {
    stage = <PhotoStage key={media.streamUrl} media={media} />;
  }

  const isApproved = isApprovedPick(item);
  const isRemoved = item.status === 'removed_by_user';

  return (
    <>
      {stage}
      <div className="pick-info pick-info-stacked">
        <div>
          <h2 className="pick-heading">{item.role || STATUS_LABELS[item.status]}</h2>
          <p className="pick-why selectable">{item.reason || item.filename}</p>
        </div>
        {item.highlights.length > 0 && (
          <div className="chip-row">
            {item.highlights.map(({ startSec, endSec, label }) => (
              <button
                key={`${startSec}-${endSec}`}
                type="button"
                className="chip"
                title={label || undefined}
                disabled={!isPlayable || !isTimed(item.kind)}
                onClick={() => seekAndPlay(mediaRef.current, startSec)}
              >
                <Play size={11} />
                {formatTimeRange(startSec, endSec)}
              </button>
            ))}
          </div>
        )}
        <div className="pick-actions">
          <button
            type="button"
            className={`btn ${isApproved ? '' : 'btn-primary'}`}
            aria-pressed={isApproved}
            title={isApproved ? 'Undo this approval' : 'Approve this pick'}
            onClick={() => void updatePickStatus(item, approveAction(item))}
          >
            {isApproved && <Check size={14} />}
            {isApproved ? STATUS_LABELS[item.status] : 'Approve'}
          </button>
          <button
            type="button"
            className="btn"
            onClick={() => void updatePickStatus(item, removeAction(item))}
          >
            {isRemoved ? 'Restore' : 'Remove'}
          </button>
          <NoteField key={item.mediaId} item={item} />
        </div>
      </div>
    </>
  );
}

/* ---------- Storyboard ---------- */

/** Highlights are what the agent plans to use. Without any, the whole clip counts. */
function beatSeconds(item: SelectionItem): number {
  if (!isTimed(item.kind)) return 0;
  if (item.highlights.length === 0) return item.durationSec ?? 0;
  return item.highlights.reduce((sum, { startSec, endSec }) => sum + Math.max(0, endSec - startSec), 0);
}

function beatLabel(item: SelectionItem): string {
  if (isTimed(item.kind)) return `${beatSeconds(item).toFixed(1)}s`;
  return item.kind === 'photo' ? 'Photo' : formatTag(item);
}

/** `01 · Hook` -> `Hook`. The strip numbers beats itself. */
const beatName = (item: SelectionItem) =>
  item.role?.replace(/^\d+[a-z]?\s*[·.:-]\s*/i, '') || item.filename;

interface StoryboardProps {
  beats: SelectionItem[];
  currentId: string | undefined;
  onSelect: (mediaId: string) => void;
}

function Storyboard({ beats, currentId, onSelect }: StoryboardProps) {
  // Audio may replace a video's soundtrack. Source durations are not a runtime estimate.
  const sourceTimes = (['video', 'audio'] as const).flatMap((kind) => {
    const seconds = beats.reduce((sum, item) => sum + (item.kind === kind ? beatSeconds(item) : 0), 0);
    return seconds > 0 ? [`${Number(seconds.toFixed(2))}s ${kind}`] : [];
  });
  return (
    <section className="storyboard-section" aria-label="Storyboard">
      <div className="storyboard-header">
        <span>Storyboard</span>
        <span className="tabular">
          {beats.length > 0 ? sourceTimes.join(' · ') : 'Approve clips to build it'}
        </span>
      </div>
      {beats.length > 0 && (
        <div className="storyboard">
          {beats.map((item, index) => (
            <button
              key={item.mediaId}
              type="button"
              className="storyboard-beat"
              title={item.filename}
              aria-pressed={item.mediaId === currentId}
              onClick={() => onSelect(item.mediaId)}
            >
              <span className="truncate">
                {String(index + 1).padStart(2, '0')} {beatName(item)}
              </span>
              <span className="text-secondary tabular">
                {beatLabel(item)}
              </span>
            </button>
          ))}
        </div>
      )}
    </section>
  );
}

/* ---------- List ---------- */

function PickRow({
  item,
  media,
  isCurrent,
  onSelect,
}: {
  item: SelectionItem;
  media: MediaItem;
  isCurrent: boolean;
  onSelect: () => void;
}) {
  const isRemoved = item.status === 'removed_by_user';
  return (
    <button
      type="button"
      className={`pick-row ${isRemoved ? 'is-removed' : ''}`}
      title={[item.filename, item.reason].filter(Boolean).join(' · ')}
      aria-pressed={isCurrent}
      onClick={onSelect}
    >
      <span className="pick-thumb">
        <Thumb media={media} size="badge" className="thumb" />
        {item.kind === 'video' && (
          <span className="tile-duration">{formatDuration(item.durationSec)}</span>
        )}
      </span>
      <div className="pick-text">
        <div className="pick-name truncate">{item.role || item.filename}</div>
        <div className="pick-reason truncate">
          {item.role ? item.filename : item.reason || STATUS_LABELS[item.status]}
        </div>
      </div>
      <span className="pick-mark" title={STATUS_LABELS[item.status]}>
        {isApprovedPick(item) && <Check size={14} aria-label={STATUS_LABELS[item.status]} />}
        {item.status === 'ai_pick' && <span className="status-dot" role="img" aria-label="Needs review" />}
        {isRemoved && <X size={13} aria-label="Removed" />}
      </span>
    </button>
  );
}

type PickFilter = 'all' | SelectionStatus;

const FILTERS: readonly { id: PickFilter; label: string; count: keyof PickCounts }[] = [
  { id: 'all', label: 'All', count: 'total' },
  { id: 'ai_pick', label: 'Needs Review', count: 'needsReview' },
  { id: 'approved', label: 'Approved', count: 'approved' },
  { id: 'added_by_user', label: 'Added', count: 'added' },
  { id: 'removed_by_user', label: 'Removed', count: 'removed' },
];

/* ---------- View ---------- */

function PicksHeader() {
  const { coverage, busy, pulling, pullApproved } = useMosaicStore((s) => ({
    coverage: s.selection?.coveragePercent,
    busy: !s.workspace || s.openingWorkspace || s.approvingAll,
    pulling: s.pulling,
    pullApproved: s.pullApproved,
  }));
  const { selected, total, removed } = useMosaicStore(selectPickCounts);

  return (
    <div className="view-toolbar">
      <h1 className="view-title picks-title">AI Picks</h1>
      <span className="text-secondary tabular truncate" title="Scan coverage measures extracted source ranges.">
        {selected} of {total - removed} selected
        {coverage != null && ` · ${coverage}% scan coverage`}
      </span>
      <div className="page-actions push-right">
        <AutoApproveToggle />
        {selected > 0 && (
          <button
            type="button"
            className="btn"
            disabled={busy || pulling}
            onClick={() => void pullApproved()}
          >
            {pulling ? 'Copying…' : 'Pull Approved'}
          </button>
        )}
        <CopyButton
          className="btn"
          disabled={busy || selected === 0}
          getText={() => buildAgentPrompt('render_picks', promptContext(getMosaicStore()))}
        >
          Copy Render Prompt
        </CopyButton>
      </div>
    </div>
  );
}

function EmptyPicks() {
  const { autoApprove, setShowCopyPrompt } = useMosaicStore((s) => ({
    autoApprove: s.settings.autoApprove,
    setShowCopyPrompt: s.setShowCopyPrompt,
  }));
  return (
    <div className="empty-state">
      <div className="empty-icon">
        <Sparkle size={40} />
      </div>
      <h1 className="empty-title">No AI picks yet</h1>
      <p className="empty-text">
        Open your project and copy a prompt into T3 Code. Your agent’s picks will appear here{' '}
        {autoApprove ? 'already approved, and you can still remove any of them.' : 'for review.'}
      </p>
      <button
        type="button"
        className="btn btn-primary"
        onClick={() => setShowCopyPrompt(true)}
      >
        Copy Prompt for T3 Code
      </button>
      <AutoApproveToggle />
    </div>
  );
}

export function AiPicksView() {
  const { selection, media, devices, bridge, approveAllPicks, busy } = useMosaicStore((s) => ({
    selection: s.selection,
    media: s.media,
    devices: s.devices,
    bridge: s.bridge,
    approveAllPicks: s.approveAllPicks,
    busy: !s.workspace || s.openingWorkspace || s.approvingAll,
  }));
  const counts = useMosaicStore(selectPickCounts);
  const [filter, setFilter] = useState<PickFilter>('all');
  /** The index lets the next clip take over when a decision moves this one out of the filter. */
  const [cursor, setCursor] = useState<{ id: string | null; index: number }>({ id: null, index: 0 });

  const items = useMemo(
    () => [...(selection?.items ?? [])].sort((a, b) => a.order - b.order),
    [selection],
  );
  const library = useMemo(() => new Map(media.map((item) => [item.id, item])), [media]);

  if (items.length === 0) return <EmptyPicks />;

  const visible = items.filter((item) => filter === 'all' || item.status === filter);
  const current =
    visible.find((item) => item.mediaId === cursor.id) ??
    visible[Math.min(cursor.index, visible.length - 1)];
  const resolve = (item: SelectionItem) => resolvePickMedia(item, library, devices, bridge);

  const showBeat = (mediaId: string) => {
    if (!visible.some((item) => item.mediaId === mediaId)) setFilter('all');
    setCursor({ id: mediaId, index: 0 });
  };

  return (
    <>
      <PicksHeader />
      <div className="review-toolbar">
        <div className="tabs" role="group" aria-label="Filter picks">
          {FILTERS.map(({ id, label, count }) => (
            <button
              key={id}
              type="button"
              aria-pressed={filter === id}
              onClick={() => {
                setFilter(id);
                setCursor({ id: current?.mediaId ?? null, index: 0 });
              }}
            >
              {label} <span>{counts[count]}</span>
            </button>
          ))}
        </div>
        {(filter === 'all' || filter === 'ai_pick') && (
          <button
            type="button"
            className="btn btn-primary"
            disabled={busy || counts.needsReview === 0}
            title="Approve all picks that need review. Removed picks stay removed. No files are copied."
            onClick={async () => {
              if (await approveAllPicks()) {
                setFilter((active) => active === 'ai_pick' ? 'all' : active);
              }
            }}
          >
            <CheckCheck size={15} />
            Approve All{counts.needsReview > 0 && ` (${counts.needsReview})`}
          </button>
        )}
      </div>
      <div className="split">
        <div className="pick-list pick-list-calm">
          {visible.map((item, index) => (
            <PickRow
              key={item.mediaId}
              item={item}
              media={resolve(item).media}
              isCurrent={item === current}
              onSelect={() => setCursor({ id: item.mediaId, index })}
            />
          ))}
          {visible.length === 0 && <p className="sidebar-note">No clips here.</p>}
        </div>
        <div className="pick-detail">
          {current ? (
            <PickDetail item={current} {...resolve(current)} />
          ) : (
            <div className="empty-state">
              <p className="empty-text">
                {filter === 'ai_pick' ? 'All picks reviewed.' : 'No picks match this filter.'}
              </p>
              <button type="button" className="btn" onClick={() => setFilter('all')}>
                Show All Picks
              </button>
            </div>
          )}
          <Storyboard
            beats={items.filter(isApprovedPick)}
            currentId={current?.mediaId}
            onSelect={showBeat}
          />
        </div>
      </div>
    </>
  );
}
