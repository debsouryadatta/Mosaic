import { useEffect, useState } from 'react';
import { formatRelativeTime } from '../../lib/format';
import { useMosaicStore } from '../../store/useMosaicStore';
import type { HealthCheckItem, HealthReport } from '../../types/mosaic';
import { CopyButton } from '../common/ui';

const STATUS_TEXT: Record<HealthCheckItem['status'], string> = {
  ready: 'Ready',
  optional_missing: 'Optional',
  action_needed: 'Needs action',
};

function CheckRow({ check }: { check: HealthCheckItem }) {
  const [open, setOpen] = useState(false);
  const { path, subtext, installCommand } = check;

  return (
    // The whole row is a click target. The button inside carries the keyboard and screen reader role.
    <div
      className={`group-row health-row ${open ? 'is-open' : ''}`}
      onClick={() => setOpen(!open)}
    >
      <button type="button" className="group-row-title" aria-expanded={open}>
        {check.name}
      </button>
      {!open && <span className="group-row-detail health-detail truncate">{check.detail}</span>}
      <div className="group-row-end">
        {installCommand && check.status !== 'ready' && (
          <span className="install-command">
            <code className="mono selectable" onClick={(event) => event.stopPropagation()}>
              {installCommand}
            </code>
            <CopyButton className="link" getText={() => installCommand}>
              Copy
            </CopyButton>
          </span>
        )}
        <span className="health-status">
          <span className={`status-dot ${check.status === 'ready' ? '' : 'is-hollow'}`} />
          {STATUS_TEXT[check.status]}
        </span>
      </div>
      {open && (
        <div className="group-row-more health-more" onClick={(event) => event.stopPropagation()}>
          <div className="selectable">
            <p>{check.detail}</p>
            {path && !check.detail.includes(path) && <p className="mono">{path}</p>}
            {subtext && <p>{subtext}</p>}
          </div>
          {path && (
            <CopyButton className="link" getText={() => path}>
              Copy path
            </CopyButton>
          )}
        </div>
      )}
    </div>
  );
}

function summaryLine({ systemSummary }: HealthReport): string {
  const { arch, osVersion, bridgeLatencyMs, workspaceFilesReady } = systemSummary;
  const isAppleSilicon = arch === 'arm64' || arch === 'aarch64';
  return [
    isAppleSilicon ? 'Apple Silicon arm64' : arch,
    osVersion,
    `Bridge ${bridgeLatencyMs < 10 ? bridgeLatencyMs.toFixed(1) : Math.round(bridgeLatencyMs)} ms`,
    workspaceFilesReady
      ? 'Workspace AGENTS.md & SKILL.md active ✓'
      : 'Workspace AGENTS.md & SKILL.md not set up',
  ].join(' · ');
}

export function HealthView() {
  const { health, checking, workspacePath, runHealth } = useMosaicStore((s) => ({
    health: s.health,
    checking: s.checkingHealth,
    workspacePath: s.workspace?.path,
    runHealth: s.runHealth,
  }));

  // Tools can be installed and projects opened after the check at launch.
  useEffect(() => void runHealth(), [runHealth, workspacePath]);

  const optionalMissing =
    health?.checks.filter(({ status }) => status === 'optional_missing').length ?? 0;
  const subtitle = health
    ? [
        `${health.requiredReady} of ${health.requiredTotal} required ready`,
        optionalMissing > 0 && `${optionalMissing} optional not installed`,
        `checked ${formatRelativeTime(health.checkedAt)}`,
      ]
        .filter(Boolean)
        .join(' · ')
    : checking
      ? 'Checking your tools'
      : 'Not checked yet';

  return (
    <div className="page">
      <div className="page-narrow health-page">
        <header className="page-header">
          <div>
            <h1 className="page-title">System Health</h1>
            <p className="page-subtitle" role="status">
              {subtitle}
            </p>
          </div>
          <button
            type="button"
            className="btn"
            disabled={checking}
            onClick={() => void runHealth()}
          >
            {checking ? 'Checking…' : 'Re-check'}
          </button>
        </header>
        {health && (
          <>
            <div className="group health-group">
              {health.checks.map((check) => (
                <CheckRow key={check.id} check={check} />
              ))}
            </div>
            <p className="health-summary">{summaryLine(health)}</p>
          </>
        )}
      </div>
    </div>
  );
}
