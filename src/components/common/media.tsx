/** Media kinds, and the monochrome artwork for files that have no picture to show. */
import {
  AudioLines,
  File,
  FileArchive,
  FileCode,
  FileText,
  Film,
  Image,
  type LucideIcon,
} from 'lucide-react';
import { useMemo, useState, type CSSProperties } from 'react';
import type { MediaItem, MediaKind } from '../../types/mosaic';

/* ---------- Kinds ---------- */

export const KIND_LABELS: Record<MediaKind, string> = {
  photo: 'Photo',
  video: 'Video',
  audio: 'Audio',
  other: 'Other',
};

/** Photos and videos have a picture. Audio and other files get artwork instead. */
export const isVisual = (kind: MediaKind): boolean => kind === 'photo' || kind === 'video';

/** Videos and audio have a duration, highlights and a player. */
export const isTimed = (kind: MediaKind): boolean => kind === 'video' || kind === 'audio';

/** What artwork needs to know. A pick has no `ext`, so it is read from the file name. */
type FileLike = Pick<MediaItem, 'kind' | 'filename'> & { ext?: string };

function extensionOf({ ext, filename }: FileLike): string {
  if (ext) return ext.toLowerCase();
  const dot = filename.lastIndexOf('.');
  return dot > 0 ? filename.slice(dot + 1).toLowerCase() : '';
}

/** `MP3`, `PDF`. Files without a usable extension read `FILE`. */
export function formatTag(file: FileLike): string {
  const ext = extensionOf(file);
  return ext && ext.length <= 6 ? ext.toUpperCase() : 'FILE';
}

const ICONS_BY_EXTENSION: Record<string, LucideIcon> = Object.fromEntries([
  ...['pdf', 'txt', 'md', 'rtf', 'doc', 'docx', 'pages', 'log'].map((ext) => [ext, FileText]),
  ...['zip', 'tar', 'gz', 'tgz', 'bz2', 'xz', '7z', 'rar', 'dmg', 'iso'].map((ext) => [
    ext,
    FileArchive,
  ]),
  ...['json', 'xml', 'csv', 'tsv', 'srt', 'vtt', 'html', 'yml', 'yaml', 'plist', 'aae'].map(
    (ext) => [ext, FileCode],
  ),
]);

export function mediaIcon(file: FileLike): LucideIcon {
  switch (file.kind) {
    case 'photo':
      return Image;
    case 'video':
      return Film;
    case 'audio':
      return AudioLines;
    case 'other':
      return ICONS_BY_EXTENSION[extensionOf(file)] ?? File;
  }
}

/* ---------- Artwork ---------- */

type ArtSize = 'badge' | 'tile' | 'stage';

const ICON_SIZES: Record<ArtSize, number> = { badge: 16, tile: 30, stage: 52 };

/** `badge` fits a thumbnail slot. `tile` and `stage` fill their parent. */
export function FileArt({ file, size }: { file: FileLike; size: ArtSize }) {
  const Icon = mediaIcon(file);
  const isTagOnly = size === 'badge' && file.kind === 'other';
  return (
    <span className={`file-art is-${size}`} aria-hidden>
      {!isTagOnly && <Icon size={ICON_SIZES[size]} />}
      {(size !== 'badge' || isTagOnly) && <span className="file-tag">{formatTag(file)}</span>}
    </span>
  );
}

interface ThumbProps {
  media: FileLike & Pick<MediaItem, 'thumbUrl'>;
  size: ArtSize;
  className?: string;
}

/** The picture of a photo or video. Anything without one, or whose picture fails, shows artwork. */
export function Thumb({ media, size, className }: ThumbProps) {
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const { kind, thumbUrl } = media;
  if (!isVisual(kind) || !thumbUrl || thumbUrl === failedUrl) {
    return <FileArt file={media} size={size} />;
  }
  return (
    <img
      className={className}
      src={thumbUrl}
      alt=""
      loading="lazy"
      decoding="async"
      onError={() => setFailedUrl(thumbUrl)}
    />
  );
}

/* ---------- Waveform ---------- */

const BAR_COUNT = 56;

/** Decorative: steady for each file name, not read from the audio. It moves only while playing. */
export function Waveform({ seed, playing }: { seed: string; playing: boolean }) {
  const bars = useMemo(() => {
    let state = 2166136261;
    for (const char of seed) state = Math.imul(state ^ char.charCodeAt(0), 16777619);
    return Array.from({ length: BAR_COUNT }, (_, index) => {
      state = Math.imul(state ^ (state >>> 15), 2246822507) + index;
      const random = (state >>> 0) / 2 ** 32;
      const envelope = Math.sin((Math.PI * (index + 0.5)) / BAR_COUNT);
      return Math.round(8 + 92 * envelope * (0.25 + 0.75 * random));
    });
  }, [seed]);

  return (
    <div className={`waveform ${playing ? 'is-playing' : ''}`} aria-hidden>
      {bars.map((height, index) => (
        <i
          key={index}
          style={{ height: `${height}%`, '--delay': `${-(index * 7) % 23}00ms` } as CSSProperties}
        />
      ))}
    </div>
  );
}
