import { Check, ChevronLeft, ChevronRight, Info, Play } from 'lucide-react';
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { formatBytes, formatTimeRange, groupMediaByDate } from '../../lib/format';
import {
  getMosaicStore,
  isApprovedPick,
  isLocalCopy,
  useMosaicStore,
} from '../../store/useMosaicStore';
import type { DeviceInfo, MediaItem, SelectionItem } from '../../types/mosaic';
import { TEMP_FOLDER, listLocalCopies } from '../common/actions';
import { Stage, Transport, handlePlayerKey, isTyping, useVideoPlayer } from '../common/player';
import { Disclosure, useModalFocus } from '../common/ui';
import { STATUS_LABELS, approveAction, removeAction } from '../views/AiPicksView';

/** Says where the bytes come from. MTP cannot stream ranges, so it buffers one clip locally. */
function sourceLabel(media: MediaItem, device: DeviceInfo | undefined): string {
  if (isLocalCopy(media)) return 'Copy on this Mac';
  if (device?.kind === 'android_mtp' || device?.status === 'mtp_fallback') {
    return `MTP · buffered in ${TEMP_FOLDER}`;
  }
  if (device?.kind === 'local_folder') return 'Local folder · 0 B copied';
  return 'Direct USB · 0 B copied';
}

/** The clips that the arrows step through: the list the preview was opened from. */
function useSiblings(current: MediaItem): MediaItem[] {
  const { activeView, browseMode, library, selection, storage, bridge } = useMosaicStore((s) => ({
    activeView: s.activeView,
    browseMode: s.browseMode,
    library: s.media,
    selection: s.selection,
    storage: s.storage,
    bridge: s.bridge,
  }));

  const list = useMemo(() => {
    if (activeView === 'selected' || activeView === 'storage') {
      return listLocalCopies({ storage, selection, library, bridge }).flatMap(
        ({ media }) => media ?? [],
      );
    }
    if (activeView === 'ai-picks') {
      const byId = new Map(library.map((item) => [item.id, item]));
      return [...(selection?.items ?? [])]
        .sort((a, b) => a.order - b.order)
        .flatMap(({ mediaId }) => byId.get(mediaId) ?? []);
    }
    return browseMode === 'all' ? groupMediaByDate(library).flatMap(({ items }) => items) : library;
  }, [activeView, browseMode, library, selection, storage, bridge]);

  return list.some(({ id }) => id === current.id) ? list : [current];
}

/* ---------- Inspector ---------- */

function NoteField({ media, pick }: { media: MediaItem; pick: SelectionItem | undefined }) {
  const updatePickStatus = useMosaicStore((s) => s.updatePickStatus);
  const saved = pick?.userNote ?? '';
  const [draft, setDraft] = useState<string | null>(null);

  const save = () => {
    if (draft !== null && draft.trim() !== saved) {
      void updatePickStatus(pick ?? media, { type: 'note', note: draft });
    }
    setDraft(null);
  };

  return (
    <input
      className="input"
      aria-label="Note for the agent"
      placeholder="Add a note for the agent"
      value={draft ?? saved}
      onChange={(event) => setDraft(event.target.value)}
      onBlur={save}
      onKeyDown={(event) => {
        if (event.key === 'Enter') event.currentTarget.blur();
      }}
    />
  );
}

/** The session token in the URL is a credential, so it is never shown. */
const publicUrl = (url: string) => url.split(/[?&]token=/)[0];

interface InspectorProps {
  media: MediaItem;
  pick: SelectionItem | undefined;
  onSeek: (seconds: number) => void;
}

function Inspector({ media, pick, onSeek }: InspectorProps) {
  const updatePickStatus = useMosaicStore((s) => s.updatePickStatus);
  const isApproved = pick !== undefined && isApprovedPick(pick);
  // A file someone placed in .mosaic/selected_media/ by hand has no original to decide on.
  const canReview = pick !== undefined || !isLocalCopy(media);

  const specs: [string, string | null | undefined][] = [
    ['Resolution', media.width && media.height ? `${media.width} × ${media.height}` : null],
    ['Codec', media.codec?.toUpperCase()],
    ['Frame rate', media.fps ? `${Math.round(media.fps * 100) / 100} fps` : null],
    ['Size', formatBytes(media.sizeBytes)],
    ['Folder', media.folderPath || '/'],
    ['Stream', `HTTP 206 · ${publicUrl(media.streamUrl)}`],
    ['Decoder', media.kind === 'video' ? '1 active, released on close' : 'None, still image'],
  ];

  return (
    <aside className="theater-inspector" aria-label="Inspector">
      <section>
        <h3 className="inspector-label">
          {pick ? [STATUS_LABELS[pick.status], pick.role].filter(Boolean).join(' · ') : 'AI Note'}
        </h3>
        <p className="inspector-reason selectable">
          {pick?.reason || 'The agent has not written a note for this clip.'}
        </p>
        {pick && pick.highlights.length > 0 && (
          <div className="highlight-list">
            {pick.highlights.map(({ startSec, endSec, label }) => (
              <button
                key={`${startSec}-${endSec}`}
                type="button"
                className="chip highlight-chip"
                disabled={media.kind !== 'video'}
                onClick={() => onSeek(startSec)}
              >
                <Play size={11} />
                {formatTimeRange(startSec, endSec)}
                {label && <span className="truncate">{label}</span>}
              </button>
            ))}
          </div>
        )}
      </section>

      {canReview && (
        <section className="inspector-decision">
          <button
            type="button"
            className={`btn ${isApproved ? '' : 'btn-primary'}`}
            aria-pressed={isApproved}
            title="Approve (A)"
            onClick={() => void updatePickStatus(pick ?? media, approveAction(pick))}
          >
            {isApproved && <Check size={14} />}
            {isApproved ? STATUS_LABELS[pick.status] : 'Approve'}
          </button>
          <button
            type="button"
            className="btn"
            title="Remove (X)"
            disabled={!pick}
            onClick={() => pick && void updatePickStatus(pick, removeAction(pick))}
          >
            {pick?.status === 'removed_by_user' ? 'Restore' : 'Remove'}
          </button>
          <NoteField key={media.id} media={media} pick={pick} />
        </section>
      )}

      <Disclosure label="Technical Specs & Stream Info" className="inspector-specs">
        <dl className="spec-list selectable">
          {specs.map(
            ([label, value]) =>
              value && (
                <div key={label} className="spec-row">
                  <dt>{label}</dt>
                  <dd>{value}</dd>
                </div>
              ),
          )}
        </dl>
      </Disclosure>
    </aside>
  );
}

/* ---------- Theater ---------- */

function Theater({ media }: { media: MediaItem }) {
  const { initialTime, device, pick, openPreview, closePreview, updatePickStatus } =
    useMosaicStore((s) => ({
      initialTime: s.previewInitialTime,
      device: s.devices.find(({ id }) => id === media.deviceId),
      pick: s.selection?.items.find(({ mediaId }) => mediaId === media.id),
      openPreview: s.openPreview,
      closePreview: s.closePreview,
      updatePickStatus: s.updatePickStatus,
    }));

  const [showInspector, setShowInspector] = useState(true);
  /** `null` follows the clip: the safe zone only matters for vertical video. */
  const [guides, setGuides] = useState<boolean | null>(null);
  const [photo, setPhoto] = useState<{ id: string; ratio: number | null } | null>(null);
  const dialogRef = useModalFocus<HTMLDivElement>();

  const isVideo = media.kind === 'video';
  const player = useVideoPlayer(isVideo ? media.streamUrl : null, {
    initialTime,
    autoPlay: true,
    knownDuration: media.durationSec,
  });

  const loadedPhoto = photo?.id === media.id ? photo : null;
  const photoFailed = loadedPhoto !== null && loadedPhoto.ratio === null;
  const failed = isVideo ? player.failed : photoFailed;
  const ratio =
    (isVideo ? player.ratio : loadedPhoto?.ratio) ||
    (media.width && media.height ? media.width / media.height : 16 / 9);
  const showGuides = guides ?? ratio < 0.8;

  const siblings = useSiblings(media);
  const index = siblings.findIndex(({ id }) => id === media.id);
  const go = (offset: number) => {
    const next = siblings[index + offset];
    if (next) openPreview(next);
  };

  const onKey = (event: KeyboardEvent): boolean => {
    if (isTyping(event.target)) return false;
    if (isVideo && handlePlayerKey(event, player)) return true;
    if (event.metaKey || event.ctrlKey || event.altKey) return false;
    const onSlider =
      event.target instanceof Element && event.target.closest('input, [role="slider"]');
    switch (event.key.toLowerCase()) {
      case 'arrowleft':
      case 'arrowright':
        if (onSlider) return false;
        go(event.key === 'ArrowLeft' ? -1 : 1);
        break;
      case 'a':
        if (!event.repeat && (pick || !isLocalCopy(media))) {
          void updatePickStatus(pick ?? media, approveAction(pick));
        }
        break;
      case 'x':
        if (!event.repeat && pick) void updatePickStatus(pick, removeAction(pick));
        break;
      default:
        return false;
    }
    event.preventDefault();
    return true;
  };

  const latestOnKey = useRef(onKey);
  useLayoutEffect(() => {
    latestOnKey.current = onKey;
  });
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      // A sheet or the palette can be open above the theater.
      const { showCopyPrompt, showCommandPalette, showReadOnlySheet } = getMosaicStore();
      if (showCopyPrompt || showCommandPalette || showReadOnlySheet) return;
      if (latestOnKey.current(event)) event.stopPropagation();
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, []);

  return (
    <div className="theater-backdrop is-window" data-theme="dark-pure">
      <div
        ref={dialogRef}
        className="theater"
        role="dialog"
        aria-modal="true"
        aria-label={`Live preview of ${media.filename}`}
        tabIndex={-1}
      >
        <header className="theater-header">
          <button type="button" className="btn-quiet" onClick={closePreview}>
            <ChevronLeft size={15} />
            Back <kbd>Esc</kbd>
          </button>
          <span className="theater-title truncate">{media.filename}</span>
          <span className="text-secondary text-sm truncate">{sourceLabel(media, device)}</span>
          <div className="theater-tools push-right">
            <button
              type="button"
              className="btn-icon"
              aria-label="Previous clip"
              disabled={index <= 0}
              onClick={() => go(-1)}
            >
              <ChevronLeft size={16} />
            </button>
            <span className="theater-index">
              {index + 1}/{siblings.length}
            </span>
            <button
              type="button"
              className="btn-icon"
              aria-label="Next clip"
              disabled={index >= siblings.length - 1}
              onClick={() => go(1)}
            >
              <ChevronRight size={16} />
            </button>
            <button
              type="button"
              className="btn-quiet"
              aria-pressed={showGuides}
              onClick={() => setGuides(!showGuides)}
            >
              Guides
            </button>
            <button
              type="button"
              className="btn-icon"
              aria-label="Inspector"
              aria-pressed={showInspector}
              onClick={() => setShowInspector(!showInspector)}
            >
              <Info size={16} />
            </button>
          </div>
        </header>

        <div className="theater-body">
          <div className="theater-cinema">
            <div className="theater-stage">
              {failed ? (
                <div className="stage-error" role="alert">
                  <p>Mosaic could not open this {media.kind}. Check the cable, then try again.</p>
                  <button
                    type="button"
                    className="btn"
                    onClick={isVideo ? player.retry : () => setPhoto(null)}
                  >
                    Try Again
                  </button>
                </div>
              ) : null}
              <div className="stage-host" hidden={failed}>
                <Stage ratio={ratio} guides={showGuides}>
                  {isVideo ? (
                    <video key={media.id} {...player.videoProps} onClick={player.toggle} />
                  ) : (
                    !photoFailed && (
                      <img
                        key={media.id}
                        src={media.streamUrl}
                        alt={media.filename}
                        decoding="async"
                        onLoad={({ currentTarget: { naturalWidth, naturalHeight } }) =>
                          setPhoto({ id: media.id, ratio: naturalWidth / naturalHeight || 1 })
                        }
                        onError={() => setPhoto({ id: media.id, ratio: null })}
                      />
                    )
                  )}
                </Stage>
              </div>
            </div>
            {isVideo && <Transport player={player} highlights={pick?.highlights} />}
          </div>
          {showInspector && <Inspector media={media} pick={pick} onSeek={player.seek} />}
        </div>
      </div>
    </div>
  );
}

/** Live preview, always pure black. The only `<video>` in the app while it is open. */
export function LivePreviewModal() {
  const media = useMosaicStore((s) => s.previewMedia);
  return media && <Theater media={media} />;
}
