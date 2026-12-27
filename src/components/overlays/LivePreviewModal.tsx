import { Check, ChevronLeft, ChevronRight, Info, Play } from 'lucide-react';
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  formatBytes,
  formatDuration,
  formatShortDate,
  formatTimeRange,
  groupMediaByDate,
} from '../../lib/format';
import {
  getMosaicStore,
  isApprovedPick,
  isLocalCopy,
  selectPlatform,
  useMosaicStore,
} from '../../store/useMosaicStore';
import type { DeviceInfo, MediaItem, SelectionItem } from '../../types/mosaic';
import { TEMP_FOLDER, listLocalCopies } from '../common/actions';
import { FileArt, Waveform, formatTag, isTimed, isVisual } from '../common/media';
import { Stage, Transport, handlePlayerKey, isTyping, useMediaPlayer, type MediaPlayer } from '../common/player';
import { Disclosure, useModalFocus } from '../common/ui';
import { STATUS_LABELS, approveAction, removeAction, resolvePickMedia } from '../views/AiPicksView';
import { getLibraryKind } from '../views/LibraryView';

/** Says where the bytes come from. MTP cannot stream ranges, so it buffers one clip locally. */
function sourceLabel(media: MediaItem, device: DeviceInfo | undefined): string {
  if (isLocalCopy(media)) return 'Copy on this computer';
  if (device?.kind === 'android_mtp' || device?.status === 'mtp_fallback') {
    return `MTP · buffered in ${TEMP_FOLDER}`;
  }
  if (device?.kind === 'local_folder') return 'Local folder · 0 B copied';
  return 'Direct USB · 0 B copied';
}

/** The clips that the arrows step through: the list the preview was opened from. */
function useSiblings(current: MediaItem): MediaItem[] {
  const { activeView, browseMode, library, selection, storage, bridge, devices } = useMosaicStore((s) => ({
    activeView: s.activeView,
    browseMode: s.browseMode,
    library: s.media,
    selection: s.selection,
    storage: s.storage,
    bridge: s.bridge,
    devices: s.devices,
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
        .flatMap((pick) => {
          const { media, isPlayable } = resolvePickMedia(pick, byId, devices, bridge);
          return isPlayable ? [media] : [];
        });
    }
    const kind = getLibraryKind();
    // The command palette can open a file that the current tab does not list.
    const listed =
      kind === 'all' || current.kind !== kind
        ? library
        : library.filter((item) => item.kind === kind);
    return browseMode === 'all' ? groupMediaByDate(listed).flatMap(({ items }) => items) : listed;
  }, [activeView, browseMode, library, selection, storage, bridge, devices, current.kind]);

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
    ['Format', isVisual(media.kind) ? null : formatTag(media)],
    ['MIME type', isVisual(media.kind) ? null : media.mimeType],
    ['Resolution', media.width && media.height ? `${media.width} × ${media.height}` : null],
    ['Codec', media.codec?.toUpperCase()],
    ['Frame rate', media.fps ? `${Math.round(media.fps * 100) / 100} fps` : null],
    ['Duration', media.kind === 'audio' ? formatDuration(media.durationSec) : null],
    ['Size', formatBytes(media.sizeBytes)],
    ['Modified', media.kind === 'other' ? formatShortDate(media.modifiedAt) : null],
    ['Folder', media.folderPath || '/'],
    ['Stream', `HTTP 206 · ${publicUrl(media.streamUrl)}`],
    ['Decoder', isTimed(media.kind) ? '1 active, released on close' : 'None'],
  ];

  return (
    <aside className="theater-inspector" aria-label="Inspector">
      <section>
        <h3 className="inspector-label">
          {pick ? [STATUS_LABELS[pick.status], pick.role].filter(Boolean).join(' · ') : 'AI Note'}
        </h3>
        <p className="inspector-reason selectable">
          {pick?.reason || 'The agent has not written a note for this file.'}
        </p>
        {pick && pick.highlights.length > 0 && (
          <div className="highlight-list">
            {pick.highlights.map(({ startSec, endSec, label }) => (
              <button
                key={`${startSec}-${endSec}`}
                type="button"
                className="chip highlight-chip"
                disabled={!isTimed(media.kind)}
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

/* ---------- Audio and other files ---------- */

function AudioStage({ media, player }: { media: MediaItem; player: MediaPlayer }) {
  return (
    <div className="audio-stage">
      {/* Clicking the artwork plays and pauses, like clicking a video. */}
      <div className="audio-art" onClick={player.toggle}>
        <Waveform seed={media.filename} playing={player.playing} />
      </div>
      <h2 className="file-title selectable">{media.filename}</h2>
      <p className="file-meta">
        {[formatTag(media), media.codec?.toUpperCase(), formatBytes(media.sizeBytes)]
          .filter((part, index, parts) => part && parts.indexOf(part) === index)
          .join(' · ')}
      </p>
      <audio key={media.id} {...player.mediaProps} />
    </div>
  );
}

const TEXT_EXTENSIONS = new Set(
  'txt md log json xml csv tsv srt vtt html yml yaml plist aae ini'.split(' '),
);
const MAX_TEXT_BYTES = 256 * 1024;
const MAX_PDF_BYTES = 10 * 1024 * 1024;

/** Contents of a small text file. Null while loading, when it is something else, or on failure. */
function useTextPreview(media: MediaItem): string | null {
  const [loaded, setLoaded] = useState<{ url: string; text: string } | null>(null);
  const { streamUrl, sizeBytes } = media;
  const isText =
    (TEXT_EXTENSIONS.has(media.ext) || media.mimeType.startsWith('text/')) &&
    sizeBytes > 0 &&
    sizeBytes <= MAX_TEXT_BYTES;

  useEffect(() => {
    if (!isText || !streamUrl) return;
    const request = new AbortController();
    const load = async () => {
      const response = await fetch(streamUrl, { signal: request.signal });
      if (!response.ok) return;
      const text = await response.text();
      // Binary property lists and the like are not worth showing.
      if (!text.includes('\0')) setLoaded({ url: streamUrl, text });
    };
    // The file card stays on screen when the text cannot be read.
    load().catch(() => {});
    return () => request.abort();
  }, [isText, streamUrl]);

  return loaded?.url === streamUrl ? loaded.text : null;
}

/** The web view draws the first page of a PDF as an image. Others fall back to the file card. */
function PdfPage({ media, onError }: { media: MediaItem; onError: () => void }) {
  return (
    <img
      className="file-page"
      src={media.streamUrl}
      alt={`First page of ${media.filename}`}
      decoding="async"
      onError={onError}
    />
  );
}

/** Mount with `key={media.id}`. */
function FileStage({ media, device }: { media: MediaItem; device: DeviceInfo | undefined }) {
  const { fileManager } = useMosaicStore(selectPlatform);
  const text = useTextPreview(media);
  const [pdfFailed, setPdfFailed] = useState(false);
  const isPdf = media.ext === 'pdf' && media.sizeBytes <= MAX_PDF_BYTES && !pdfFailed;
  const isLocal = isLocalCopy(media);
  const details = [
    formatTag(media),
    formatBytes(media.sizeBytes),
    media.mimeType,
    media.modifiedAt && `Modified ${formatShortDate(media.modifiedAt)}`,
  ];

  return (
    <div className="file-stage">
      {text !== null && (
        <pre className="file-text selectable" tabIndex={0}>
          {text}
        </pre>
      )}
      {isPdf && <PdfPage media={media} onError={() => setPdfFailed(true)} />}
      {text === null && !isPdf && (
        <div className="file-emblem">
          <FileArt file={media} size="stage" />
        </div>
      )}
      <h2 className="file-title selectable">{media.filename}</h2>
      <p className="file-meta">{details.filter(Boolean).join(' · ')}</p>
      <p className="file-path mono selectable">
        {isLocal ? media.relativePath : [device?.name, media.relativePath].filter(Boolean).join(' › ')}
      </p>
      <p className="file-note">
        {isLocal
          ? `Copy on this computer. Open it from ${fileManager}.`
          : 'Read-only file on device — approve & pull to open locally'}
      </p>
    </div>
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
  const hasPlayer = isTimed(media.kind);
  const player = useMediaPlayer(hasPlayer ? media.streamUrl : null, {
    initialTime,
    autoPlay: true,
    knownDuration: media.durationSec,
  });

  const loadedPhoto = photo?.id === media.id ? photo : null;
  const photoFailed = loadedPhoto !== null && loadedPhoto.ratio === null;
  const failed = hasPlayer ? player.failed : photoFailed;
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
    if (hasPlayer && handlePlayerKey(event, player)) return true;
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
            {isVisual(media.kind) && (
              <button
                type="button"
                className="btn-quiet"
                aria-pressed={showGuides}
                onClick={() => setGuides(!showGuides)}
              >
                Guides
              </button>
            )}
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
                  <p>
                    {media.kind === 'audio'
                      ? 'Mosaic could not play this audio. Its format may not be supported, or the cable may be loose.'
                      : `Mosaic could not open this ${media.kind}. Check the cable, then try again.`}
                  </p>
                  <button
                    type="button"
                    className="btn"
                    onClick={hasPlayer ? player.retry : () => setPhoto(null)}
                  >
                    Try Again
                  </button>
                </div>
              ) : null}
              <div className="stage-host" hidden={failed}>
                {media.kind === 'audio' && <AudioStage media={media} player={player} />}
                {media.kind === 'other' && (
                  <FileStage key={media.id} media={media} device={device} />
                )}
                {isVisual(media.kind) && (
                  <Stage ratio={ratio} guides={showGuides}>
                    {isVideo ? (
                      <video key={media.id} {...player.mediaProps} onClick={player.toggle} />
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
                )}
              </div>
            </div>
            {hasPlayer && <Transport player={player} highlights={pick?.highlights} />}
          </div>
          {showInspector && <Inspector media={media} pick={pick} onSeek={player.seek} />}
        </div>
      </div>
    </div>
  );
}

/** Live preview, always pure black. The only `<video>` or `<audio>` in the app while it is open. */
export function LivePreviewModal() {
  const media = useMosaicStore((s) => s.previewMedia);
  return media && <Theater media={media} />;
}
