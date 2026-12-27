import { Cable, HardDrive, Lock, SunMoon, Zap, type LucideIcon } from 'lucide-react';
import { useEffect, useState, type CSSProperties, type ReactNode } from 'react';
import { formatBytes } from '../../lib/format';
import { resolveTheme, selectPlatform, useMosaicStore } from '../../store/useMosaicStore';
import { PULLED_FOLDER, TEMP_FOLDER, THEMES, chooseTheme } from '../common/actions';
import { CopyButton, Switch } from '../common/ui';

interface RowProps {
  title: ReactNode;
  detail?: ReactNode;
  children?: ReactNode;
}

function Row({ title, detail, children }: RowProps) {
  return (
    <div className="group-row">
      <span className="group-row-title">{title}</span>
      {detail && <span className="group-row-detail settings-detail truncate">{detail}</span>}
      <div className="group-row-end">{children}</div>
    </div>
  );
}

/* ---------- Appearance ---------- */

function Appearance() {
  const { settings, updateSettings } = useMosaicStore((s) => ({
    settings: s.settings,
    updateSettings: s.updateSettings,
  }));
  const theme = resolveTheme(settings);
  return (
    <>
      <div className="theme-grid settings-themes" role="radiogroup" aria-label="Theme">
        {THEMES.map(({ id, label, hex }) => (
          <button
            key={id}
            type="button"
            className="theme-card"
            role="radio"
            aria-checked={theme === id}
            onClick={() => chooseTheme(id)}
          >
            <span className="theme-swatch" data-theme={id} />
            {label}
            <code className="mono theme-hex">{hex}</code>
          </button>
        ))}
      </div>
      <div className="group">
        <Row title="Match System Appearance">
          <Switch
            label="Match System Appearance"
            checked={settings.matchSystemAppearance}
            onChange={(matchSystemAppearance) => void updateSettings({ matchSystemAppearance })}
          />
        </Row>
        <Row title="Always Show Video Durations">
          <Switch
            label="Always Show Video Durations"
            checked={settings.alwaysShowDurations}
            onChange={(alwaysShowDurations) => void updateSettings({ alwaysShowDurations })}
          />
        </Row>
      </div>
    </>
  );
}

/* ---------- Cache ---------- */

const MIN_CAP = 50;
const MAX_CAP = 500;

/** Saves on release: lowering the cap evicts thumbnails, so dragging must not do it. */
function CacheCapRow() {
  const [draft, setDraft] = useState<number | null>(null);
  const [purging, setPurging] = useState(false);
  const { cap, usedBytes, updateSettings, clearStorageBucket } = useMosaicStore((s) => ({
    cap: s.settings.thumbnailCacheCapMb,
    usedBytes: s.storage?.thumbnailCache.bytes ?? 0,
    updateSettings: s.updateSettings,
    clearStorageBucket: s.clearStorageBucket,
  }));
  const value = draft ?? cap;

  const commit = () => {
    if (draft !== null && draft !== cap) void updateSettings({ thumbnailCacheCapMb: draft });
    setDraft(null);
  };
  const purge = async () => {
    setPurging(true);
    await clearStorageBucket('thumbnail_cache');
    setPurging(false);
  };

  return (
    <Row title="Thumbnail Cache Cap" detail={`${formatBytes(usedBytes)} used`}>
      <input
        type="range"
        className="slider"
        aria-label="Thumbnail cache cap in megabytes"
        min={MIN_CAP}
        max={MAX_CAP}
        step={10}
        value={value}
        style={
          { '--value': `${((value - MIN_CAP) / (MAX_CAP - MIN_CAP)) * 100}%` } as CSSProperties
        }
        onChange={(event) => setDraft(Number(event.target.value))}
        onPointerUp={commit}
        onKeyUp={commit}
        onBlur={commit}
      />
      <output className="settings-cap">{value} MB</output>
      <button
        type="button"
        className="link"
        disabled={purging || usedBytes === 0}
        onClick={() => void purge()}
      >
        Purge
      </button>
    </Row>
  );
}

function Cache() {
  const { settings, updateSettings, setActiveView } = useMosaicStore((s) => ({
    settings: s.settings,
    updateSettings: s.updateSettings,
    setActiveView: s.setActiveView,
  }));
  const folder = <code className="mono">{TEMP_FOLDER}</code>;
  return (
    <>
      <div className="group">
        <CacheCapRow />
        <Row title={<>Auto-clear {folder} after render</>}>
          <Switch
            label="Auto-clear temp cache after render"
            checked={settings.autoClearTempAfterRender}
            onChange={(autoClearTempAfterRender) =>
              void updateSettings({ autoClearTempAfterRender })
            }
          />
        </Row>
        <Row title={<>Auto-clear {folder} on quit</>}>
          <Switch
            label="Auto-clear temp cache on quit"
            checked={settings.autoClearTempOnQuit}
            onChange={(autoClearTempOnQuit) => void updateSettings({ autoClearTempOnQuit })}
          />
        </Row>
      </div>
      <button
        type="button"
        className="link-quiet settings-link"
        onClick={() => setActiveView('storage')}
      >
        Open Storage &amp; Cleanup Tab →
      </button>
    </>
  );
}

/* ---------- Performance ---------- */

function Performance() {
  return (
    <>
      <div className="group">
        <Row title="Single Video Decoder & Direct HTTP 206 Streaming">
          <span className="settings-locked">
            Always On <Lock size={12} />
          </span>
        </Row>
      </div>
      <p className="settings-note">
        Each player releases its video on close. Devices that support seeking stream in small
        ranges. Android MTP buffers the clip you play in the temporary cache.
      </p>
    </>
  );
}

/* ---------- Agent bridge ---------- */

const SCAFFOLD = [
  'AGENTS.md',
  'CLAUDE.md',
  '.agents/skills/media-curator/SKILL.md',
  '.claude/skills/media-curator/SKILL.md',
  '.mosaic/',
] as const;

function AgentBridge() {
  const {
    baseUrl,
    workspace,
    filesReady,
    checking,
    autoApprove,
    revealLabel,
    runHealth,
    revealInFinder,
    updateSettings,
  } = useMosaicStore((s) => ({
    baseUrl: s.bridge?.baseUrl,
    workspace: s.workspace,
    filesReady: s.health?.systemSummary.workspaceFilesReady,
    checking: s.checkingHealth,
    autoApprove: s.settings.autoApprove,
    revealLabel: selectPlatform(s).revealLabel,
    runHealth: s.runHealth,
    revealInFinder: s.revealInFinder,
    updateSettings: s.updateSettings,
  }));
  const workspacePath = workspace?.path;

  // The health report knows whether the agent files exist in the project that is open now.
  useEffect(() => void runHealth(), [runHealth, workspacePath]);

  const fileStatus = !workspacePath
    ? 'No project open'
    : filesReady
      ? 'Ready ✓'
      : checking
        ? 'Checking…'
        : 'Not found';

  return (
    <>
      <div className="group">
        <Row
          title="Auto-Approve AI Picks"
          detail={<code className="mono">.mosaic/settings.json</code>}
        >
          <Switch
            label="Auto-Approve AI Picks"
            checked={autoApprove}
            onChange={(next) => void updateSettings({ autoApprove: next })}
          />
        </Row>
      </div>
      <p className="settings-note settings-note-spaced">
        When on (default), agents automatically approve their proposed picks, copy verified
        originals into <code className="mono">{PULLED_FOLDER}</code>, and render without waiting for
        manual review. Turn off to review picks manually before copying. Connected devices always
        remain strictly read-only.
      </p>
      <div className="group">
        <Row title="Local Endpoint" detail={<code className="mono">{baseUrl ?? 'Not running'}</code>}>
          {baseUrl && (
            <CopyButton className="link" getText={() => baseUrl}>
              Copy
            </CopyButton>
          )}
        </Row>
        <Row
          title="Workspace"
          detail={
            <code className="mono" title={workspacePath}>
              {workspacePath ?? 'No project open'}
            </code>
          }
        >
          {workspacePath && (
            <button
              type="button"
              className="link"
              title={revealLabel}
              onClick={() => void revealInFinder(workspacePath)}
            >
              Reveal
            </button>
          )}
        </Row>
        {SCAFFOLD.map((file) => (
          <Row key={file} title={<code className="mono">{file}</code>}>
            <span className="group-row-detail">{fileStatus}</span>
          </Row>
        ))}
      </div>
    </>
  );
}

/* ---------- View ---------- */

const CATEGORIES: readonly { id: string; label: string; Icon: LucideIcon; Panel: () => ReactNode }[] =
  [
    { id: 'appearance', label: 'Appearance', Icon: SunMoon, Panel: Appearance },
    { id: 'cache', label: 'Cache & Cleanup', Icon: HardDrive, Panel: Cache },
    { id: 'performance', label: 'Performance', Icon: Zap, Panel: Performance },
    { id: 'agent', label: 'Agent Bridge', Icon: Cable, Panel: AgentBridge },
  ];

export function SettingsView() {
  const [current, setCurrent] = useState(CATEGORIES[0]!);
  const { Panel } = current;
  return (
    <div className="split">
      <nav className="settings-rail" aria-label="Settings">
        {CATEGORIES.map((category) => (
          <button
            key={category.id}
            type="button"
            className="nav-item"
            aria-current={category === current ? 'page' : undefined}
            onClick={() => setCurrent(category)}
          >
            <category.Icon size={16} />
            <span className="nav-label">{category.label}</span>
          </button>
        ))}
      </nav>
      <div className="page">
        <div className="settings-column">
          <h1 className="page-title settings-title">{current.label}</h1>
          <Panel />
        </div>
      </div>
    </div>
  );
}
