import { Film } from 'lucide-react';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { formatBytes, formatDuration, formatRelativeTime } from '../../lib/format';
import {
  getMosaicStore,
  selectPickCounts,
  selectPlatform,
  useMosaicStore,
} from '../../store/useMosaicStore';
import type { OutputFile } from '../../types/mosaic';
import {
  OUTPUT_FOLDER,
  getRequestedOutput,
  openRevision,
  outputRelativePath,
  rememberOutput,
} from '../common/actions';
import { Stage, Transport, handlePlayerKey, isTyping, useMediaPlayer } from '../common/player';
import { ConfirmButton, Disclosure, formatCount } from '../common/ui';

type Framing = '9:16' | '16:9';

const FRAMINGS: readonly Framing[] = ['9:16', '16:9'];
const RATIOS: Record<OutputFile['aspect'], number> = { '9:16': 9 / 16, '16:9': 16 / 9, other: 16 / 9 };

/** `Goa_Sunset_Reel_v2_9x16.mp4` -> `Goa Sunset Reel v2`. The aspect has its own label. */
const displayName = (name: string) =>
  name
    .replace(/\.[^.]+$/, '')
    .replace(/[_-](9x16|16x9)$/i, '')
    .replace(/_/g, ' ');

/* ---------- Rail ---------- */

function OutputRow({
  output,
  isActive,
  onSelect,
}: {
  output: OutputFile;
  isActive: boolean;
  onSelect: () => void;
}) {
  const meta = [
    output.aspect !== 'other' && output.aspect,
    formatDuration(output.durationSec),
    formatBytes(output.sizeBytes),
  ];
  return (
    <button
      type="button"
      className="output-row"
      aria-pressed={isActive}
      title={output.name}
      onClick={onSelect}
    >
      <span className={`output-shape ${output.aspect === '9:16' ? 'is-vertical' : ''}`} />
      <span className="output-text">
        <span className="output-name truncate">{displayName(output.name)}</span>
        <span className="output-meta truncate">{meta.filter(Boolean).join(' · ')}</span>
        <span className="output-meta truncate">{formatRelativeTime(output.modifiedAt)}</span>
      </span>
    </button>
  );
}

function Specs({ output }: { output: OutputFile }) {
  const specs: [string, string | null | undefined][] = [
    ['Frame', output.width && output.height ? `${output.width} × ${output.height}` : null],
    ['Frame rate', output.fps ? `${Math.round(output.fps * 100) / 100} fps` : null],
    ['Codec', output.codec?.toUpperCase()],
    ['Size', formatBytes(output.sizeBytes)],
  ];
  return (
    <Disclosure label="Specs" className="output-specs">
      <dl className="spec-list">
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
  );
}

/* ---------- Studio ---------- */

/** Mount with a key per file version, so a new render never reuses the old stream. */
function Studio({ output }: { output: OutputFile }) {
  const { theaterOpen, storage, revealInFinder, deleteStorageEntry, showToast } = useMosaicStore(
    (s) => ({
      theaterOpen: s.previewMedia !== null,
      storage: s.storage,
      revealInFinder: s.revealInFinder,
      deleteStorageEntry: s.deleteStorageEntry,
      showToast: s.showToast,
    }),
  );
  const { revealLabel } = useMosaicStore(selectPlatform);
  /** `null` shows the render in its own shape. */
  const [framing, setFraming] = useState<Framing | null>(null);
  const [guides, setGuides] = useState<boolean | null>(null);
  const [deleting, setDeleting] = useState(false);

  // One decoder at a time: the theater takes over while it is open.
  const player = useMediaPlayer(theaterOpen ? null : output.streamUrl, {
    knownDuration: output.durationSec,
  });

  const nativeRatio =
    player.ratio ??
    (output.width && output.height ? output.width / output.height : RATIOS[output.aspect]);
  const ratio = framing ? RATIOS[framing] : nativeRatio;
  const showGuides = guides ?? ratio < 0.8;
  const shownFraming = framing ?? output.aspect;
  const relativePath = outputRelativePath(output, storage);

  const onKey = (event: KeyboardEvent) => {
    const { previewMedia, showCopyPrompt, showCommandPalette, showReadOnlySheet } =
      getMosaicStore();
    if (previewMedia || showCopyPrompt || showCommandPalette || showReadOnlySheet) return;
    if (!event.defaultPrevented && !isTyping(event.target)) handlePlayerKey(event, player);
  };
  const latestOnKey = useRef(onKey);
  useLayoutEffect(() => {
    latestOnKey.current = onKey;
  });
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => latestOnKey.current(event);
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  const remove = async () => {
    setDeleting(true);
    if (await deleteStorageEntry('outputs', relativePath)) showToast(`${output.name} deleted.`);
    setDeleting(false);
  };

  return (
    <section className="output-player" data-theme="dark-pure" aria-label={output.name}>
      <header className="output-bar">
        <h2 className="output-title truncate" title={output.name}>
          {output.name}
        </h2>
        <div className="output-tools">
          <div className="segmented" role="group" aria-label="Framing">
            {FRAMINGS.map((option) => (
              <button
                key={option}
                type="button"
                aria-pressed={shownFraming === option}
                title={option === output.aspect ? 'Original framing' : `Preview cropped to ${option}`}
                onClick={() => setFraming(option)}
              >
                {option}
              </button>
            ))}
          </div>
          <button
            type="button"
            className="btn-quiet"
            aria-pressed={showGuides}
            onClick={() => setGuides(!showGuides)}
          >
            Guides
          </button>
        </div>
        <div className="output-tools">
          <button
            type="button"
            className="btn-quiet"
            title={revealLabel}
            onClick={() => void revealInFinder(output.path)}
          >
            Reveal
          </button>
          <ConfirmButton
            className="btn-quiet"
            label="Delete"
            description={`Delete ${output.name}`}
            disabled={deleting}
            onConfirm={() => void remove()}
          />
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => openRevision({ file: `${OUTPUT_FOLDER}${relativePath}`, atSec: player.time })}
          >
            Revise
          </button>
        </div>
      </header>

      <div className="theater-stage">
        {player.failed && (
          <div className="stage-error" role="alert">
            <p>This render could not be played. It may still be writing.</p>
            <button type="button" className="btn" onClick={player.retry}>
              Try Again
            </button>
          </div>
        )}
        <div className="stage-host" hidden={player.failed}>
          <Stage
            ratio={ratio}
            crop={framing !== null && framing !== output.aspect}
            guides={showGuides}
          >
            {!theaterOpen && <video {...player.mediaProps} onClick={player.toggle} />}
          </Stage>
        </div>
      </div>
      <Transport player={player} />
    </section>
  );
}

/* ---------- View ---------- */

export function OutputsView() {
  const { needsReview, selected } = useMosaicStore(selectPickCounts);
  const { outputs, setShowCopyPrompt, setActiveView } = useMosaicStore((s) => ({
    outputs: s.outputs,
    setShowCopyPrompt: s.setShowCopyPrompt,
    setActiveView: s.setActiveView,
  }));
  const [activePath, setActivePath] = useState(getRequestedOutput);

  // Rust lists the newest render first.
  const active = outputs.find(({ path }) => path === activePath) ?? outputs[0];

  if (!active) {
    return (
      <div className="empty-state">
        <Film size={36} className="text-secondary" />
        <h1 className="empty-title">No rendered outputs yet</h1>
        <p className="empty-text">
          {needsReview > 0
            ? 'Open AI Picks to approve one suggestion or use Approve All for the remaining picks.'
            : selected > 0
              ? 'Copy the render prompt into T3 Code to edit the selected files. Finished videos appear here.'
              : 'Copy a prompt into T3 Code to get suggestions for your first edit.'}
        </p>
        {needsReview > 0 ? (
          <button type="button" className="btn" onClick={() => setActiveView('ai-picks')}>
            Review AI Picks ({needsReview})
          </button>
        ) : (
          <button type="button" className="btn" onClick={() => setShowCopyPrompt(true)}>
            {selected > 0 ? 'Open Render Prompt' : 'Copy Prompt'}
          </button>
        )}
      </div>
    );
  }

  return (
    <div className="split">
      <aside className="output-rail is-slim" aria-label="Outputs">
        <header className="output-rail-header">
          <h1 className="view-title">Outputs</h1>
          <span className="text-secondary text-sm">{formatCount(outputs.length, 'render')}</span>
        </header>
        {outputs.map((output) => (
          <OutputRow
            key={output.path}
            output={output}
            isActive={output === active}
            onSelect={() => {
              rememberOutput(output.path);
              setActivePath(output.path);
            }}
          />
        ))}
        <Specs output={active} />
      </aside>
      <Studio key={`${active.path}:${active.modifiedAt}`} output={active} />
    </div>
  );
}
