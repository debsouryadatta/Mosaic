import { ChevronRight } from 'lucide-react';
import { useState } from 'react';
import { formatRelativeTime } from '../../lib/format';
import { useMosaicStore } from '../../store/useMosaicStore';
import '../../styles/views-a.css';
import type { WorkspaceSummary } from '../../types/mosaic';

const SCAFFOLD: readonly { label: string; path?: string }[] = [
  { label: 'AGENTS.md' },
  { label: '.agents/skills/…/SKILL.md', path: '.agents/skills/media-curator/SKILL.md' },
  { label: 'CLAUDE.md' },
  { label: '.claude/skills/…/SKILL.md', path: '.claude/skills/media-curator/SKILL.md' },
];

/** Everything else Mosaic creates, all inside `.mosaic/`. */
const DATA_FILES = [
  'temp_cache/',
  'selection.json',
  'selected_media/',
  'status.json',
  'output/',
  'manifest.json',
  'settings.json',
] as const;

const plural = (count: number, noun: string) => `${count} ${noun}${count === 1 ? '' : 's'}`;

function describe({ pickCount, outputCount, lastOpenedAt }: WorkspaceSummary): string {
  return [
    pickCount != null && plural(pickCount, 'pick'),
    outputCount != null && plural(outputCount, 'output'),
    formatRelativeTime(lastOpenedAt),
  ]
    .filter(Boolean)
    .join(' · ');
}

export function WelcomeView() {
  const [showFiles, setShowFiles] = useState(false);
  const { recents, defaultDir, opening, openWorkspace } = useMosaicStore((s) => ({
    recents: s.recentWorkspaces,
    defaultDir: s.settings.defaultWorkspaceDir,
    opening: s.openingWorkspace,
    openWorkspace: s.openWorkspace,
  }));

  return (
    <div className="welcome">
      <section>
        <img className="logo" src="/mosaic-rhythm.png" alt="" width={52} height={52} />
        <h1 className="welcome-title">Mosaic</h1>
        <p className="welcome-tagline">Local USB media curation for any AI agent.</p>
        <div className="welcome-actions">
          <button
            type="button"
            className="btn btn-primary btn-lg"
            disabled={opening}
            onClick={() => void openWorkspace()}
          >
            New / Open Workspace…
          </button>
          <button
            type="button"
            className="btn btn-lg"
            title={defaultDir}
            disabled={opening || !defaultDir}
            onClick={() => void openWorkspace(defaultDir)}
          >
            Open Project Workspace
          </button>
        </div>
        <button
          type="button"
          className="disclosure welcome-disclosure"
          aria-expanded={showFiles}
          onClick={() => setShowFiles(!showFiles)}
        >
          Auto-creates AGENTS.md, SKILL.md & one .mosaic/ folder
          <ChevronRight size={12} />
        </button>
        {showFiles && (
          <ul className="scaffold-list mono">
            {SCAFFOLD.map(({ label, path }) => (
              <li key={label} title={path}>
                {label}
              </li>
            ))}
            <li className="scaffold-data">
              .mosaic/
              <ul className="scaffold-list">
                {DATA_FILES.map((name) => (
                  <li key={name} title={`.mosaic/${name}`}>
                    {name}
                  </li>
                ))}
              </ul>
            </li>
          </ul>
        )}
      </section>

      <section>
        <h2 className="recent-heading">Recent Projects</h2>
        {recents.length === 0 && (
          <p className="text-secondary">Projects you open will show up here.</p>
        )}
        {recents.slice(0, 6).map((recent) => (
          <button
            key={recent.path}
            type="button"
            className="recent-row"
            title={recent.path}
            disabled={opening}
            onClick={() => void openWorkspace(recent.path)}
          >
            <div className="truncate">
              <div className="recent-name truncate">{recent.name}</div>
              <div className="recent-meta tabular truncate">{describe(recent)}</div>
            </div>
          </button>
        ))}
      </section>
    </div>
  );
}
