import { ChevronRight } from 'lucide-react';
import { useState } from 'react';
import { formatBytes, formatDuration, formatRelativeTime } from '../../lib/format';
import { selectPickCounts, useMosaicStore } from '../../store/useMosaicStore';
import type { AgentState, StatusFile, StorageEntry } from '../../types/mosaic';
import { Disclosure } from '../common/ui';
import { isAgentActive } from '../layout/StatusBar';

const clampPercent = (value: number) => Math.min(100, Math.max(0, value));
const formatPercent = (value: number) => `${Math.round(value * 10) / 10}%`;

const TITLES: Record<AgentState, string> = {
  idle: 'Agent is idle',
  analyzing: 'Inspecting footage',
  pulling: 'Copying approved originals',
  rendering: 'Rendering',
  cleaning: 'Clearing temporary data',
  completed: 'Finished',
  error: 'Agent needs attention',
};

/* ---------- Progress ---------- */

function CoverageLog({ status }: { status: StatusFile }) {
  return (
    <div className="coverage">
      {status.coverage.length === 0 && (
        <p className="text-secondary text-sm">No clips have been scanned yet.</p>
      )}
      {status.coverage.map((clip, index) => {
        const evidence = [
          clip.relativePath,
          formatDuration(clip.durationSec),
          clip.keyframes && 'keyframes',
          clip.audioWav && 'audio',
          clip.reinspectedRanges.length > 0 && `rechecked ${clip.reinspectedRanges.join(', ')}`,
        ];
        return (
          <div
            key={`${clip.deviceId ?? ''}:${clip.relativePath ?? index}`}
            className="coverage-row"
            title={evidence.filter(Boolean).join(' · ')}
          >
            <span className="truncate">{clip.filename}</span>
            <span
              className="progress"
              role="meter"
              aria-label={`${clip.filename} scanned`}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={clip.percentScanned}
            >
              <span style={{ width: `${clampPercent(clip.percentScanned)}%` }} />
            </span>
            <span className="coverage-value">{formatPercent(clip.percentScanned)}</span>
          </div>
        );
      })}
      {status.recentLogs.length > 0 && (
        <ul className="log" aria-label="Recent media-bridge commands">
          {status.recentLogs.map(({ time, command }, index) => (
            <li key={index}>
              <span>{time}</span>
              <span>{command}</span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function ProgressCard({ status }: { status: StatusFile | null }) {
  const setShowCopyPrompt = useMosaicStore((s) => s.setShowCopyPrompt);

  if (!status) {
    return (
      <section className="card">
        <h2 className="card-header">Agent is idle</h2>
        <p className="agent-note">
          Copy a prompt into T3 Code. Progress appears here as soon as your agent starts.
        </p>
        <button type="button" className="btn btn-primary" onClick={() => setShowCopyPrompt(true)}>
          Copy Prompt
        </button>
      </section>
    );
  }

  // Annotated, so the type guard does not narrow `status` to never in the idle branches below.
  const isActive: boolean = isAgentActive(status);
  const percent = clampPercent(status.progressPercent);
  const skipped = status.skippedSegments;
  const coverage = [
    status.coveragePercent != null && `${formatPercent(status.coveragePercent)} scan coverage`,
    skipped != null && `${skipped} skipped ${skipped === 1 ? 'segment' : 'segments'}`,
  ].filter(Boolean);

  return (
    <section className="card" aria-live="polite">
      <div className="card-header">
        <h2 className="truncate">{TITLES[status.state] ?? status.state}</h2>
        <span className="agent-live">
          <span className={`status-dot ${isActive ? 'is-live' : 'is-hollow'}`} />
          {isActive ? '.mosaic/status.json · live' : `Updated ${formatRelativeTime(status.updatedAt)}`}
        </span>
      </div>
      {status.phase && <p className="agent-note">{status.phase}</p>}
      {status.message && status.message !== status.phase && (
        <p className="agent-note">{status.message}</p>
      )}
      <div className="progress-label">
        <span className="truncate">
          {status.totalClips > 0
            ? `${status.processedClips} of ${status.totalClips} clips`
            : 'No clips queued'}
          {isActive && status.currentClip && (
            <span className="text-secondary"> · {status.currentClip}</span>
          )}
        </span>
        <span>{Math.round(percent)}%</span>
      </div>
      <div
        className="progress"
        role="progressbar"
        aria-label="Agent progress"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(percent)}
      >
        <span style={{ width: `${percent}%` }} />
      </div>
      <p className="agent-coverage">
        {coverage.length > 0 ? coverage.join(' · ') : 'Coverage appears after the first scan.'}
      </p>
      <Disclosure label="Inspect coverage & bridge log">
        <CoverageLog status={status} />
      </Disclosure>
    </section>
  );
}

/* ---------- Temp cache ---------- */

const CATEGORIES = [
  { id: 'frames', label: 'Frames', tone: 'tone-1' },
  { id: 'audio', label: 'Audio', tone: 'tone-2' },
  { id: 'mtp_preview', label: 'Android preview', tone: 'tone-3' },
  { id: 'other', label: 'Other', tone: 'tone-hollow' },
] as const;

function breakdown(entries: StorageEntry[]) {
  const known = new Set<string>(CATEGORIES.map(({ id }) => id));
  return CATEGORIES.map((category) => ({
    ...category,
    bytes: entries
      .filter((entry) => (known.has(entry.category) ? entry.category : 'other') === category.id)
      .reduce((sum, entry) => sum + entry.bytes, 0),
  })).filter(({ bytes }) => bytes > 0);
}

const LIFECYCLE = ['Active', 'Clearing', '0 MB'] as const;

function TempCacheCard() {
  const [clearing, setClearing] = useState(false);
  const { temp, state, autoClear, clearStorageBucket, setActiveView, showToast } = useMosaicStore(
    (s) => ({
      temp: s.storage?.tempCache,
      state: s.agentStatus?.state,
      autoClear: s.settings.autoClearTempAfterRender,
      clearStorageBucket: s.clearStorageBucket,
      setActiveView: s.setActiveView,
      showToast: s.showToast,
    }),
  );
  const bytes = temp?.bytes ?? 0;
  const parts = breakdown(temp?.entries ?? []);
  const total = parts.reduce((sum, part) => sum + part.bytes, 0);
  const stage: (typeof LIFECYCLE)[number] =
    clearing || (state === 'cleaning' && bytes > 0) ? 'Clearing' : bytes > 0 ? 'Active' : '0 MB';

  const clear = async () => {
    setClearing(true);
    if (await clearStorageBucket('temp_cache')) {
      showToast(`${formatBytes(bytes)} of temporary data cleared.`);
    }
    setClearing(false);
  };

  return (
    <section className="card">
      <div className="card-header">
        <h2>Temp Cache: {formatBytes(bytes)}</h2>
        <span className="agent-live">
          {autoClear ? 'Auto-clears when render completes' : 'Auto-clear is off'}
        </span>
      </div>
      {parts.length > 0 && (
        <>
          <div className="progress agent-temp" aria-hidden>
            {parts.map((part) => (
              <span
                key={part.id}
                className={`storage-segment ${part.tone}`}
                style={{ width: `${(part.bytes / total) * 100}%` }}
              />
            ))}
          </div>
          <ul className="legend">
            {parts.map((part) => (
              <li key={part.id}>
                <span className={`legend-swatch ${part.tone}`} />
                {part.label} <span className="legend-value">{formatBytes(part.bytes)}</span>
              </li>
            ))}
          </ul>
        </>
      )}
      <div className="agent-temp-footer">
        <ol className="lifecycle" aria-label="Temp cache lifecycle">
          {LIFECYCLE.map((step, index) => (
            <li key={step} aria-current={step === stage ? 'step' : undefined}>
              {index > 0 && <ChevronRight size={12} aria-hidden />}
              {step}
            </li>
          ))}
        </ol>
        <button type="button" className="link-quiet" onClick={() => setActiveView('storage')}>
          Manage all in Storage →
        </button>
        <button
          type="button"
          className="btn"
          disabled={clearing || bytes === 0}
          onClick={() => void clear()}
        >
          {clearing ? 'Clearing…' : 'Clear Temp Now'}
        </button>
      </div>
    </section>
  );
}

/* ---------- View ---------- */

export function AgentActivityView() {
  const pending = useMosaicStore((s) => selectPickCounts(s).needsReview);
  const { status, setShowCopyPrompt, setActiveView } = useMosaicStore((s) => ({
    status: s.agentStatus,
    setShowCopyPrompt: s.setShowCopyPrompt,
    setActiveView: s.setActiveView,
  }));
  return (
    <div className="page">
      <div className="page-narrow">
        <header className="page-header agent-header">
          <div>
            <h1 className="page-title">Agent Activity</h1>
            <p className="page-subtitle">{status?.agentName || 'Waiting for your AI agent'}</p>
          </div>
          {pending > 0 ? (
            <button type="button" className="btn btn-primary" onClick={() => setActiveView('ai-picks')}>
              Review AI Picks ({pending})
            </button>
          ) : status && (
            <button type="button" className="btn" onClick={() => setShowCopyPrompt(true)}>
              Copy Prompt
            </button>
          )}
        </header>
        <ProgressCard status={status} />
        <TempCacheCard />
      </div>
    </div>
  );
}
