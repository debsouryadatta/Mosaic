import { Check, Lock } from 'lucide-react';
import { useEffect, useReducer, useState } from 'react';
import { formatBytes, formatRelativeTime } from '../../lib/format';
import { selectPickCounts, useMosaicStore } from '../../store/useMosaicStore';
import '../../styles/views-a.css';
import type { AgentState, StatusFile } from '../../types/mosaic';

const ACTIVE_LABELS: Partial<Record<AgentState, string>> = {
  analyzing: 'Analyzing',
  pulling: 'Copying',
  rendering: 'Rendering',
  cleaning: 'Clearing temp files',
};

export const isAgentActive = (status: StatusFile | null): status is StatusFile =>
  status !== null && status.state in ACTIVE_LABELS;

function progressText(status: StatusFile): string {
  const count = status.totalClips > 0 ? ` ${status.processedClips} of ${status.totalClips}` : '';
  const clip = status.currentClip ? ` · ${status.currentClip}` : '';
  return `${ACTIVE_LABELS[status.state]}${count}${clip}`;
}

function idleText(status: StatusFile | null): string {
  if (status?.state === 'error') return 'Agent needs attention';
  const synced = formatRelativeTime(status?.updatedAt);
  return synced ? `Synced · ${synced}` : 'Agent idle';
}

function AgentLine() {
  const { status, setActiveView } = useMosaicStore((s) => ({
    status: s.agentStatus,
    setActiveView: s.setActiveView,
  }));

  // Keeps "2m ago" honest while nothing else changes.
  const [, tick] = useReducer((count: number) => count + 1, 0);
  useEffect(() => {
    const timer = setInterval(tick, 30_000);
    return () => clearInterval(timer);
  }, []);

  const isActive = isAgentActive(status);
  const pending = useMosaicStore((s) => s.activeView === 'ai-picks' ? 0 : selectPickCounts(s).needsReview);
  const review = status?.state === 'idle' && pending > 0;
  const percent = Math.min(100, Math.max(0, status?.progressPercent ?? 0));

  return (
    <div>
      {review && (
        <button type="button" className="link" onClick={() => setActiveView('ai-picks')}>
          Review AI Picks ({pending})
        </button>
      )}
      <button
        type="button"
        className="link-quiet agent-line"
        title={status?.message || 'Agent Activity'}
        onClick={() => setActiveView('agent')}
      >
        <span className="truncate">{isActive ? progressText(status) : idleText(status)}</span>
        {isActive && (
          <span className="progress" role="progressbar" aria-label="Agent progress" aria-valuenow={percent}>
            <span style={{ width: `${percent}%` }} />
          </span>
        )}
      </button>
    </div>
  );
}

function TempCache() {
  const [clearing, setClearing] = useState(false);
  const { bytes, setActiveView, clearStorageBucket } = useMosaicStore((s) => ({
    bytes: s.storage?.tempCache.bytes,
    setActiveView: s.setActiveView,
    clearStorageBucket: s.clearStorageBucket,
  }));

  const clear = async () => {
    setClearing(true);
    await clearStorageBucket('temp_cache');
    setClearing(false);
  };

  return (
    <div>
      <button type="button" className="link-quiet" onClick={() => setActiveView('storage')}>
        Temp {formatBytes(bytes)}
        {bytes === 0 && <Check size={12} aria-label="Clean" />}
      </button>
      {!!bytes && (
        <>
          <span aria-hidden>·</span>
          <button type="button" className="link" disabled={clearing} onClick={() => void clear()}>
            {clearing ? 'Clearing…' : 'Clear'}
          </button>
        </>
      )}
    </div>
  );
}

export function StatusBar() {
  const setShowReadOnlySheet = useMosaicStore((s) => s.setShowReadOnlySheet);
  return (
    <footer className="statusbar">
      <div>
        <button type="button" className="link-quiet" onClick={() => setShowReadOnlySheet(true)}>
          <Lock size={11} />
          Read-Only USB
        </button>
      </div>
      <AgentLine />
      <TempCache />
    </footer>
  );
}
