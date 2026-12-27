import {
  Activity,
  CircleCheck,
  Copy,
  Eraser,
  Film,
  Folder,
  HardDrive,
  Images,
  Lock,
  Search,
  Settings,
  Sparkle,
  Stethoscope,
  SunMoon,
  type LucideIcon,
} from 'lucide-react';
import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { formatBytes, formatDuration } from '../../lib/format';
import {
  resolveTheme,
  selectPickCounts,
  selectPlatform,
  useMosaicStore,
} from '../../store/useMosaicStore';
import type { PlatformInfo } from '../../lib/platform';
import type { ActiveView } from '../../types/mosaic';
import { THEMES, chooseTheme } from '../common/actions';
import { KIND_LABELS, isTimed, mediaIcon } from '../common/media';
import { useModalFocus } from '../common/ui';

interface Command {
  id: string;
  label: string;
  Icon: LucideIcon;
  /** Quiet text after the label. */
  detail?: string;
  shortcut?: string;
  /** Extra words that should find this command. */
  keywords?: string;
  /** Only listed while searching, so the first screen stays short. */
  searchOnly?: boolean;
  /** Runs without closing the palette. */
  keepOpen?: boolean;
  run: () => unknown;
}

const shortcutList = ({ modKey, shiftKey }: PlatformInfo): readonly [string, string][] => [
  ['Play / pause', 'Space'],
  ['Back 5s, pause, ahead 5s', 'J K L'],
  ['Previous / next clip in preview', '← →'],
  ['Approve clip', 'A'],
  ['Remove clip', 'X'],
  ['Library inspector', 'I'],
  ['Switch views', `${modKey}1 – ${modKey}5`],
  ['Command palette', `${modKey}K`],
  ['Copy prompt', `${modKey}${shiftKey}C`],
  ['System Health', `${modKey}${shiftKey}H`],
  ['Settings', `${modKey},`],
  ['Close', 'Esc'],
];

const MAX_CLIPS = 6;

function useCommands(query: string): Command[] {
  const store = useMosaicStore();
  const { media, recentWorkspaces, workspace, storage, settings } = store;
  const theme = resolveTheme(settings);
  const { modKey, shiftKey } = selectPlatform(store);

  // Scans the whole library, so it only runs when the query or the library changes.
  const clips = useMemo(
    () =>
      query
        ? media.filter((item) => item.filename.toLowerCase().includes(query)).slice(0, MAX_CLIPS)
        : [],
    [media, query],
  );

  const counts = selectPickCounts(store);
  const tempBytes = storage?.tempCache.bytes ?? 0;
  const go = (view: ActiveView) => () => store.setActiveView(view);

  const commands: Command[] = [
    {
      id: 'copy-prompt',
      label: 'Copy Prompt for T3 Code',
      Icon: Copy,
      shortcut: `${modKey}${shiftKey}C`,
      keywords: 'agent codex claude reel short film',
      run: () => store.setShowCopyPrompt(true),
    },
    {
      id: 'clear-temp',
      label: 'Clear Temp Cache',
      Icon: Eraser,
      detail: tempBytes > 0 ? `${formatBytes(tempBytes)} → 0 MB` : '0 MB ✓',
      keywords: 'storage cleanup delete frames audio',
      run: async () => {
        if (tempBytes === 0) return store.showToast('Temp cache is already empty.');
        if (await store.clearStorageBucket('temp_cache')) {
          store.showToast(`${formatBytes(tempBytes)} of temporary data cleared.`);
        }
      },
    },
    { id: 'library', label: 'Go to Library', Icon: Images, shortcut: `${modKey}1`, run: go('library') },
    {
      id: 'ai-picks',
      label: 'Go to AI Picks',
      Icon: Sparkle,
      detail: String(counts.total - counts.removed),
      shortcut: `${modKey}2`,
      keywords: 'review approve',
      run: go('ai-picks'),
    },
    {
      id: 'selected',
      label: 'Go to Selected',
      Icon: CircleCheck,
      detail: String(counts.selected),
      shortcut: `${modKey}3`,
      keywords: 'copied originals pull',
      run: go('selected'),
    },
    {
      id: 'outputs',
      label: 'Go to Outputs',
      Icon: Film,
      detail: String(store.outputs.length),
      shortcut: `${modKey}4`,
      keywords: 'renders reels videos',
      run: go('outputs'),
    },
    {
      id: 'storage',
      label: 'Go to Storage',
      Icon: HardDrive,
      detail: storage ? formatBytes(storage.totalLocalBytes) : undefined,
      shortcut: `${modKey}5`,
      keywords: 'cleanup space cache',
      run: go('storage'),
    },
    {
      id: 'health',
      label: 'Open System Health',
      Icon: Stethoscope,
      shortcut: `${modKey}${shiftKey}H`,
      keywords: 'diagnostics ffmpeg adb check',
      run: go('health'),
    },
    {
      id: 'theme',
      label: 'Switch Theme',
      Icon: SunMoon,
      keywords: 'appearance dark light pure black soft carbon white paper',
      keepOpen: true,
      run: () => {
        const next = (THEMES.findIndex(({ id }) => id === theme) + 1) % THEMES.length;
        chooseTheme(THEMES[next]!.id);
      },
    },
    {
      id: 'settings',
      label: 'Open Settings',
      Icon: Settings,
      shortcut: `${modKey},`,
      keywords: 'preferences',
      searchOnly: true,
      run: go('settings'),
    },
    {
      id: 'agent',
      label: 'Open Agent Activity',
      Icon: Activity,
      keywords: 'status progress coverage log',
      searchOnly: true,
      run: go('agent'),
    },
    {
      id: 'read-only',
      label: 'How Read-Only Protection Works',
      Icon: Lock,
      keywords: 'usb safe unplug',
      searchOnly: true,
      run: () => store.setShowReadOnlySheet(true),
    },
    {
      id: 'open-workspace',
      label: 'New / Open Workspace…',
      Icon: Folder,
      keywords: 'project folder',
      searchOnly: true,
      run: () => store.openWorkspace(),
    },
    ...recentWorkspaces
      .filter(({ path }) => path !== workspace?.path)
      .map(({ name, path }): Command => ({
        id: `workspace:${path}`,
        label: `Open ${name}`,
        Icon: Folder,
        detail: 'Project',
        keywords: 'switch workspace recent',
        searchOnly: true,
        run: () => store.openWorkspace(path),
      })),
  ];

  const words = query.split(/\s+/).filter(Boolean);
  const matches = commands.filter(({ label, keywords = '', searchOnly }) => {
    if (words.length === 0) return !searchOnly;
    const text = `${label} ${keywords}`.toLowerCase();
    return words.every((word) => text.includes(word));
  });

  return [
    ...matches,
    ...clips.map((item): Command => ({
      id: `clip:${item.id}`,
      label: item.filename,
      Icon: mediaIcon(item),
      detail: (isTimed(item.kind) && formatDuration(item.durationSec)) || KIND_LABELS[item.kind],
      run: () => store.openPreview(item),
    })),
  ];
}

function ThemeSwitcher() {
  const theme = useMosaicStore((s) => resolveTheme(s.settings));
  return (
    <span className="palette-themes">
      {THEMES.map(({ id, short }) => (
        <button
          key={id}
          type="button"
          tabIndex={-1}
          aria-pressed={theme === id}
          onClick={(event) => {
            event.stopPropagation();
            chooseTheme(id);
          }}
        >
          {short}
        </button>
      ))}
    </span>
  );
}

function Palette() {
  const [query, setQuery] = useState('');
  const [cursor, setCursor] = useState(0);
  const [showShortcuts, setShowShortcuts] = useState(false);
  const setShowCommandPalette = useMosaicStore((s) => s.setShowCommandPalette);
  const platform = useMosaicStore(selectPlatform);
  const inputRef = useModalFocus<HTMLInputElement>();
  const listRef = useRef<HTMLDivElement>(null);

  const commands = useCommands(query.trim().toLowerCase());
  const active = Math.min(cursor, commands.length - 1);
  const close = () => setShowCommandPalette(false);

  useEffect(() => {
    listRef.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' });
  }, [active, commands.length]);

  const run = (command: Command) => {
    if (!command.keepOpen) close();
    void command.run();
  };

  const onKeyDown = (event: KeyboardEvent) => {
    // Enter confirms text in an input method editor before it runs a command.
    if (event.nativeEvent.isComposing) return;
    if (event.key === '?' && !query) {
      event.preventDefault();
      setShowShortcuts(!showShortcuts);
      return;
    }
    if (showShortcuts || commands.length === 0) return;
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      const step = event.key === 'ArrowDown' ? 1 : -1;
      setCursor((active + step + commands.length) % commands.length);
    } else if (event.key === 'Enter' && event.target === inputRef.current) {
      event.preventDefault();
      const command = commands[active];
      if (command) run(command);
    }
  };

  return (
    <div
      className="scrim"
      onMouseDown={(event) => event.target === event.currentTarget && close()}
    >
      <div
        className="palette"
        role="dialog"
        aria-modal="true"
        aria-label="Command palette"
        onKeyDown={onKeyDown}
        // Clicking a command or theme keeps the caret in the search field, so the arrow keys work on.
        onMouseDown={(event) => {
          if (event.target !== inputRef.current) event.preventDefault();
        }}
      >
        <div className="palette-search">
          <Search size={17} />
          <input
            ref={inputRef}
            role="combobox"
            aria-label="Search commands and clips"
            aria-expanded={!showShortcuts}
            aria-controls="palette-list"
            aria-activedescendant={
              !showShortcuts && commands[active] ? `command-${active}` : undefined
            }
            placeholder="Search commands and clips"
            autoComplete="off"
            spellCheck={false}
            value={query}
            onChange={(event) => {
              setQuery(event.target.value);
              setCursor(0);
              setShowShortcuts(false);
            }}
          />
          <button
            type="button"
            className="btn-quiet"
            aria-pressed={showShortcuts}
            onClick={() => setShowShortcuts(!showShortcuts)}
          >
            ? Shortcuts
          </button>
        </div>

        {showShortcuts ? (
          <dl className="palette-list shortcut-list">
            {shortcutList(platform).map(([label, keys]) => (
              <div key={label}>
                <dt>{label}</dt>
                <dd>
                  <kbd>{keys}</kbd>
                </dd>
              </div>
            ))}
          </dl>
        ) : (
          <div
            ref={listRef}
            id="palette-list"
            className="palette-list"
            role="listbox"
            aria-label="Commands"
          >
            {commands.map((command, index) => {
              const { id, label, detail, shortcut, Icon } = command;
              return (
                <div
                  key={id}
                  id={`command-${index}`}
                  className="palette-item"
                  role="option"
                  aria-selected={index === active}
                  // Not mouseenter: scrolling with the arrow keys must not move the highlight.
                  onMouseMove={() => index !== active && setCursor(index)}
                  onClick={() => run(command)}
                >
                  <Icon size={16} />
                  <span className="truncate">{label}</span>
                  {detail && <span className="palette-detail">{detail}</span>}
                  {id === 'theme' && <ThemeSwitcher />}
                  {shortcut && <kbd className="kbd">{shortcut}</kbd>}
                </div>
              );
            })}
            {commands.length === 0 && <p className="palette-empty">Nothing matches “{query}”.</p>}
          </div>
        )}
      </div>
    </div>
  );
}

export function CommandPalette() {
  return useMosaicStore((s) => s.showCommandPalette) && <Palette />;
}
