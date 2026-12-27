/** The video and audio player shared by the preview theater and the Outputs studio. */
import { Pause, Play, Volume2, VolumeX } from 'lucide-react';
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent,
  type ReactNode,
} from 'react';
import { formatDuration, formatTimeRange } from '../../lib/format';
import type { HighlightRange, Maybe } from '../../types/mosaic';

/** Stops playback and frees the decoder and its HTTP stream (ARCHITECTURE.md, anti-leak rules). */
export function releaseMedia(element: HTMLMediaElement): void {
  element.pause();
  element.removeAttribute('src');
  element.load();
}

/** Survives clip changes, so muting one clip keeps the next one quiet. */
const sound = { volume: 1, muted: false };

interface PlayerOptions {
  initialTime?: number;
  autoPlay?: boolean;
  /** Shown until the file reports its own duration. */
  knownDuration?: Maybe<number>;
}

/**
 * Drives one `<video {...player.mediaProps}>` or `<audio {...player.mediaProps}>`.
 *
 * `src` is attached here instead of in JSX. React updates attributes before effect cleanups run,
 * so a cleanup that removes `src` would otherwise remove the next clip's URL.
 */
export function useMediaPlayer(
  src: string | null,
  { initialTime = 0, autoPlay = false, knownDuration }: PlayerOptions = {},
) {
  const ref = useRef<HTMLMediaElement | null>(null);
  const attach = useCallback((element: HTMLMediaElement | null) => {
    ref.current = element;
  }, []);
  /** Latest seek target while the element is busy, so scrubbing never queues USB reads. */
  const pendingSeek = useRef<number | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [playing, setPlaying] = useState(false);
  const [time, setTime] = useState(0);
  const [loadedDuration, setLoadedDuration] = useState<number | null>(null);
  const [ratio, setRatio] = useState<number | null>(null);
  const [failed, setFailed] = useState(false);
  const [volume, setVolumeState] = useState(sound.volume);
  const [muted, setMutedState] = useState(sound.muted);

  const duration = loadedDuration ?? knownDuration ?? 0;

  const seek = (seconds: number) => {
    const element = ref.current;
    if (!element) return;
    const target = Math.min(Math.max(0, seconds), duration || Infinity);
    setTime(target);
    if (element.readyState === 0 || element.seeking) pendingSeek.current = target;
    else element.currentTime = target;
  };

  const flushSeek = () => {
    const target = pendingSeek.current;
    pendingSeek.current = null;
    if (target !== null && ref.current) ref.current.currentTime = target;
  };

  useEffect(() => {
    const element = ref.current;
    if (!element || !src) return;
    setPlaying(false);
    setLoadedDuration(null);
    setRatio(null);
    setFailed(false);
    element.volume = sound.volume;
    element.muted = sound.muted;
    element.src = src;
    // Rejected when the clip is closed early or autoplay is blocked. The play button still works.
    if (autoPlay) element.play().catch(() => {});
    return () => releaseMedia(element);
  }, [src, autoPlay, attempt]);

  useEffect(() => {
    pendingSeek.current = null;
    seek(initialTime);
    // Only a new clip or a new requested start time may move the playhead.
  }, [src, initialTime]);

  const toggle = () => {
    const element = ref.current;
    if (!element) return;
    if (element.paused) element.play().catch(() => {});
    else element.pause();
  };

  const setVolume = (value: number) => {
    sound.volume = value;
    sound.muted = value === 0;
    setVolumeState(value);
    setMutedState(sound.muted);
    if (ref.current) {
      ref.current.volume = value;
      ref.current.muted = sound.muted;
    }
  };

  const toggleMute = () => {
    if (muted && volume === 0) return setVolume(1);
    sound.muted = !muted;
    setMutedState(sound.muted);
    if (ref.current) ref.current.muted = sound.muted;
  };

  return {
    playing,
    time,
    duration,
    ratio,
    failed,
    volume,
    muted,
    seek,
    step: (delta: number) => seek((pendingSeek.current ?? ref.current?.currentTime ?? 0) + delta),
    toggle,
    setVolume,
    toggleMute,
    retry: () => {
      pendingSeek.current = time;
      setAttempt((count) => count + 1);
    },
    mediaProps: {
      ref: attach,
      playsInline: true,
      preload: 'metadata',
      onPlay: () => setPlaying(true),
      onPause: () => setPlaying(false),
      onSeeked: flushSeek,
      onLoadedMetadata: () => {
        const element = ref.current;
        if (!element) return;
        if (Number.isFinite(element.duration)) setLoadedDuration(element.duration);
        if (element instanceof HTMLVideoElement) {
          const { videoWidth, videoHeight } = element;
          if (videoWidth > 0 && videoHeight > 0) setRatio(videoWidth / videoHeight);
        }
        flushSeek();
      },
      onTimeUpdate: () => {
        const element = ref.current;
        if (!element || element.seeking || pendingSeek.current !== null) return;
        setTime(element.currentTime);
      },
      onError: () => {
        if (ref.current?.hasAttribute('src')) setFailed(true);
      },
    } as const,
  };
}

export type MediaPlayer = ReturnType<typeof useMediaPlayer>;

/* ---------- Keyboard ---------- */

/** True while a key press belongs to a text field. */
export function isTyping(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target instanceof HTMLInputElement) return target.type !== 'range';
  return target instanceof HTMLTextAreaElement || target.isContentEditable;
}

/** Space, J, K and L. Returns true when the key was used. */
export function handlePlayerKey(event: KeyboardEvent, player: MediaPlayer): boolean {
  if (event.metaKey || event.ctrlKey || event.altKey) return false;
  switch (event.key.toLowerCase()) {
    case ' ':
      // Space presses a button reached with Tab, but not one that was only clicked.
      if (event.target instanceof HTMLButtonElement && event.target.matches(':focus-visible')) {
        return false;
      }
      // Holding Space to open the theater must not flicker between play and pause.
      if (!event.repeat) player.toggle();
      break;
    case 'k':
      if (!event.repeat) player.toggle();
      break;
    case 'j':
      player.step(-5);
      break;
    case 'l':
      player.step(5);
      break;
    default:
      return false;
  }
  event.preventDefault();
  return true;
}

/* ---------- Stage ---------- */

interface StageProps {
  /** Width divided by height. */
  ratio: number;
  /** Fills the frame and trims the overflow, to try another aspect. */
  crop?: boolean;
  guides: boolean;
  children: ReactNode;
}

/** The largest frame of this shape that fits the space. */
export function Stage({ ratio, crop = false, guides, children }: StageProps) {
  return (
    <div className="stage-fit">
      <div
        className={`stage-frame ${crop ? 'is-cropped' : ''}`}
        style={{ '--ratio': ratio } as CSSProperties}
      >
        {children}
        {guides && (
          <div className={`corner-guides ${ratio < 0.8 ? 'is-vertical' : ''}`} aria-hidden>
            <i />
            <i />
            <i />
            <i />
          </div>
        )}
      </div>
    </div>
  );
}

/* ---------- Transport ---------- */

interface TransportProps {
  player: MediaPlayer;
  highlights?: readonly HighlightRange[];
}

const NO_HIGHLIGHTS: readonly HighlightRange[] = [];

export function Transport({ player, highlights = NO_HIGHLIGHTS }: TransportProps) {
  const { time, duration, playing, muted, volume, seek } = player;
  const percent = (seconds: number) =>
    duration > 0 ? Math.min(100, Math.max(0, (seconds / duration) * 100)) : 0;
  const audible = muted ? 0 : volume;

  const seekToPointer = (event: PointerEvent<HTMLDivElement>) => {
    const { left, width } = event.currentTarget.getBoundingClientRect();
    if (width > 0) seek(((event.clientX - left) / width) * duration);
  };

  const onSliderKey = (event: ReactKeyboardEvent) => {
    const target = {
      ArrowLeft: time - 1,
      ArrowRight: time + 1,
      Home: 0,
      End: duration,
    }[event.key];
    if (target === undefined) return;
    event.preventDefault();
    event.stopPropagation();
    seek(target);
  };

  return (
    <div className="transport">
      <div
        className="timeline"
        onPointerDown={(event) => {
          if (event.button !== 0) return;
          event.currentTarget.setPointerCapture(event.pointerId);
          seekToPointer(event);
        }}
        onPointerMove={(event) => {
          if (event.currentTarget.hasPointerCapture(event.pointerId)) seekToPointer(event);
        }}
      >
        {highlights.map((range) => (
          <button
            key={`${range.startSec}-${range.endSec}`}
            type="button"
            className="timeline-highlight"
            style={{
              left: `${percent(range.startSec)}%`,
              width: `${percent(range.endSec) - percent(range.startSec)}%`,
            }}
            title={[formatTimeRange(range.startSec, range.endSec), range.label]
              .filter(Boolean)
              .join(' · ')}
            aria-label={`Go to highlight ${formatTimeRange(range.startSec, range.endSec)}`}
            onPointerDown={(event) => event.stopPropagation()}
            onClick={() => seek(range.startSec)}
          />
        ))}
        <div
          className="timeline-playhead"
          role="slider"
          tabIndex={0}
          aria-label="Playhead"
          aria-valuemin={0}
          aria-valuemax={Math.round(duration)}
          aria-valuenow={Math.round(time)}
          aria-valuetext={`${formatDuration(time)} of ${formatDuration(duration)}`}
          style={{ left: `${percent(time)}%` }}
          onKeyDown={onSliderKey}
        />
      </div>
      <div className="transport-controls">
        <div>
          <span>
            <span className="transport-time">{formatDuration(time)}</span> /{' '}
            {formatDuration(duration) || '--:--'}
          </span>
        </div>
        <div>
          <button
            type="button"
            className="btn-quiet"
            title="Back 5 seconds (J)"
            onClick={() => player.step(-5)}
          >
            -5s
          </button>
          <button
            type="button"
            className="play-button"
            aria-label={playing ? 'Pause' : 'Play'}
            title={playing ? 'Pause (Space)' : 'Play (Space)'}
            onClick={player.toggle}
          >
            {playing ? <Pause size={15} /> : <Play size={15} />}
          </button>
          <button
            type="button"
            className="btn-quiet"
            title="Ahead 5 seconds (L)"
            onClick={() => player.step(5)}
          >
            +5s
          </button>
        </div>
        <div>
          <button
            type="button"
            className="btn-icon"
            aria-label={audible === 0 ? 'Unmute' : 'Mute'}
            onClick={player.toggleMute}
          >
            {audible === 0 ? <VolumeX size={16} /> : <Volume2 size={16} />}
          </button>
          <input
            type="range"
            className="slider slider-compact"
            aria-label="Volume"
            min={0}
            max={1}
            step={0.05}
            value={audible}
            style={{ '--value': `${audible * 100}%` } as CSSProperties}
            onChange={(event) => player.setVolume(Number(event.target.value))}
          />
        </div>
      </div>
    </div>
  );
}
