import { useVirtualizer } from '@tanstack/react-virtual';
import {
  Check,
  ChevronDown,
  Info,
  LayoutGrid,
  List,
  Lock,
  Play,
  Smartphone,
  Sparkle,
  TriangleAlert,
  Unplug,
  Usb,
  X,
  type LucideIcon,
} from 'lucide-react';
import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type MouseEvent,
  type ReactNode,
} from 'react';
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
  selectActiveDevice,
  useMosaicStore,
} from '../../store/useMosaicStore';
import '../../styles/views-a.css';
import type {
  DeviceInfo,
  MediaItem,
  MediaKind,
  MediaOrientation,
  SelectionItem,
  SelectionStatus,
} from '../../types/mosaic';
import { KIND_LABELS, Thumb, formatTag, isTimed, isVisual } from '../common/media';
import { Popover } from '../layout/Titlebar';
import { STATUS_LABELS, approveAction, removeAction } from './AiPicksView';

/* ---------- Filters ---------- */

type ClipLength = 'short' | 'medium' | 'long';

interface Filters {
  only4k: boolean;
  shape: MediaOrientation | null;
  length: ClipLength | null;
  status: SelectionStatus | null;
}

const NO_FILTERS: Filters = { only4k: false, shape: null, length: null, status: null };

const SHAPES: readonly [MediaOrientation, string][] = [
  ['vertical', '9:16 Vertical'],
  ['horizontal', '16:9 Horizontal'],
];
const LENGTHS: readonly [ClipLength, string][] = [
  ['short', '< 30s'],
  ['medium', '30s–2m'],
  ['long', '> 2m'],
];
const STATUSES: readonly [SelectionStatus | null, string][] = [
  [null, 'All'],
  ['ai_pick', 'AI Picks'],
  ['approved', 'Approved'],
  ['added_by_user', 'Added'],
  ['removed_by_user', 'Removed'],
];

function clipLength({ kind, durationSec }: MediaItem): ClipLength | null {
  if (!isTimed(kind) || durationSec == null) return null;
  if (durationSec < 30) return 'short';
  return durationSec <= 120 ? 'medium' : 'long';
}

type PickMap = Map<string, SelectionItem>;

const matches = (item: MediaItem, filters: Filters, picks: PickMap) =>
  (!filters.only4k || item.is4k === true) &&
  (!filters.shape || item.orientation === filters.shape) &&
  (!filters.length || clipLength(item) === filters.length) &&
  (!filters.status || picks.get(item.id)?.status === filters.status);

/* ---------- Sorting (list mode) ---------- */

type SortKey = 'name' | 'date' | 'duration' | 'size' | 'status';

interface Sort {
  key: SortKey;
  direction: 1 | -1;
}

const COLUMNS: readonly { key: SortKey; label: string; isNumber?: boolean }[] = [
  { key: 'name', label: 'Media' },
  { key: 'date', label: 'Date' },
  { key: 'duration', label: 'Duration', isNumber: true },
  { key: 'size', label: 'Size', isNumber: true },
  { key: 'status', label: 'Status' },
];

const captureDate = (item: MediaItem) => item.createdAt ?? item.modifiedAt;

function sortMedia(items: MediaItem[], { key, direction }: Sort, picks: PickMap): MediaItem[] {
  if (key === 'name') {
    const collator = new Intl.Collator('en', { numeric: true });
    return [...items].sort((a, b) => collator.compare(a.filename, b.filename) * direction);
  }
  const statusOrder = Object.keys(STATUS_LABELS);
  const value = (item: MediaItem): number => {
    switch (key) {
      case 'date':
        return Date.parse(captureDate(item) ?? '') || 0;
      case 'duration':
        return item.durationSec ?? -1;
      case 'size':
        return item.sizeBytes;
      case 'status': {
        // Clips without a decision come after every status.
        const status = picks.get(item.id)?.status;
        return status ? statusOrder.indexOf(status) : statusOrder.length;
      }
    }
  };
  // Dates are parsed once per item, not once per comparison.
  return items
    .map((item) => ({ item, value: value(item) }))
    .sort((a, b) => (a.value - b.value) * direction)
    .map(({ item }) => item);
}

/* ---------- Session preferences ---------- */

interface LibraryPrefs {
  kind: MediaKind | 'all';
  mode: 'grid' | 'list';
  filters: Filters;
  sort: Sort;
  showInspector: boolean;
}

/** Views unmount when the user switches tabs. This keeps the toolbar as they left it. */
let sessionPrefs: LibraryPrefs = {
  kind: 'all',
  mode: 'grid',
  filters: NO_FILTERS,
  sort: { key: 'date', direction: -1 },
  showInspector: false,
};

/** The open tab. The preview theater steps through the same kind of file. */
export const getLibraryKind = (): LibraryPrefs['kind'] => sessionPrefs.kind;

/* ---------- Sizes ---------- */

interface Tally {
  count: number;
  bytes: number;
}

type Totals = Record<LibraryPrefs['kind'], Tally>;

/** Everything in the open folder or device, before tabs and filters. */
function tallyMedia(media: readonly MediaItem[]): Totals {
  const empty = (): Tally => ({ count: 0, bytes: 0 });
  const totals: Totals = {
    all: empty(),
    photo: empty(),
    video: empty(),
    audio: empty(),
    other: empty(),
  };
  for (const { kind, sizeBytes } of media) {
    for (const tally of [totals.all, totals[kind]]) {
      tally.count += 1;
      tally.bytes += sizeBytes;
    }
  }
  return totals;
}

/* ---------- Keyboard ---------- */

/**
 * Window-level shortcuts while the library is on screen. Return true when the key was used.
 * Off while the user types, or while a popover, a sheet or the preview theater is open.
 */
function useLibraryKeys(handler: (event: KeyboardEvent) => boolean): void {
  const latest = useRef(handler);
  useLayoutEffect(() => {
    latest.current = handler;
  });
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
      const store = getMosaicStore();
      if (
        store.previewMedia ||
        store.showCopyPrompt ||
        store.showCommandPalette ||
        store.showReadOnlySheet
      ) {
        return;
      }
      const { target } = event;
      if (target instanceof Element && target.closest('input, textarea')) return;
      if (document.querySelector('.popover')) return;
      if (latest.current(event)) event.preventDefault();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);
}

/** True when Space should press the control reached with Tab instead of opening the preview. */
function isOnOtherControl({ target }: KeyboardEvent): boolean {
  return (
    target instanceof HTMLButtonElement &&
    !target.hasAttribute('data-media') &&
    target.matches(':focus-visible')
  );
}

/* ---------- Gallery ---------- */

/** `reveal` asks the gallery to scroll to the item. Clicks leave the scroll position alone. */
interface Selected {
  id: string;
  reveal: boolean;
}

interface GalleryProps {
  items: MediaItem[];
  picks: PickMap;
  selected: Selected | null;
  onSelect: (id: string | null, reveal?: boolean) => void;
  onPreview: (item: MediaItem) => void;
}

/** Clicking empty space clears the selection, as in a file manager. */
const clearOnEmptyClick = (onSelect: GalleryProps['onSelect']) => (event: MouseEvent) => {
  if (!(event.target as Element).closest('[data-media], button')) onSelect(null);
};

const GUTTER = 28;
const GAP = 12;
const MIN_TILE = 176;
const HEADING_HEIGHT = 46;
/** Room to scroll the last row clear of the floating capsule. */
const CAPSULE_SPACE = 88;

type GridRow =
  | { type: 'heading'; label: string; count: number }
  | { type: 'media'; items: MediaItem[] };

function StatusMark({ pick }: { pick: SelectionItem | undefined }) {
  if (!pick) return null;
  if (isApprovedPick(pick)) return <Check className="tile-mark" size={16} />;
  if (pick.status === 'ai_pick') return <Sparkle className="tile-mark tile-mark-pick" size={14} />;
  return null;
}

function MediaTile({
  item,
  pick,
  isSelected,
  onSelect,
  onPreview,
}: {
  item: MediaItem;
  pick: SelectionItem | undefined;
  isSelected: boolean;
  onSelect: GalleryProps['onSelect'];
  onPreview: GalleryProps['onPreview'];
}) {
  const isFile = !isVisual(item.kind);
  const duration = isTimed(item.kind) ? formatDuration(item.durationSec) : '';
  const label = [item.filename, duration, pick && STATUS_LABELS[pick.status]]
    .filter(Boolean)
    .join(', ');
  const state = `${isSelected ? 'is-selected' : ''} ${pick?.status === 'removed_by_user' ? 'is-removed' : ''}`;
  return (
    <button
      type="button"
      className={`media-tile ${state}`}
      data-media
      aria-label={label}
      aria-pressed={isSelected}
      onClick={() => onSelect(item.id)}
      onDoubleClick={() => onPreview(item)}
    >
      <Thumb media={item} size="tile" />
      <StatusMark pick={pick} />
      {isFile ? (
        <span className="tile-file" title={item.filename}>
          <span className="truncate">{item.filename}</span>
          <span className="tile-file-meta">{duration || formatBytes(item.sizeBytes)}</span>
        </span>
      ) : (
        duration && <span className="tile-duration">{duration}</span>
      )}
    </button>
  );
}

function MediaGrid({ items, picks, selected, onSelect, onPreview }: GalleryProps) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);

  useLayoutEffect(() => {
    const element = scrollRef.current;
    if (!element) return;
    const measure = () => setWidth(element.clientWidth);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const innerWidth = Math.max(0, width - 2 * GUTTER);
  const columns = Math.max(2, Math.floor((innerWidth + GAP) / (MIN_TILE + GAP)));
  const tileSize = (innerWidth - GAP * (columns - 1)) / columns;

  const groups = useMemo(() => groupMediaByDate(items), [items]);
  const rows = useMemo(() => {
    const result: GridRow[] = [];
    for (const group of groups) {
      result.push({ type: 'heading', label: group.label, count: group.items.length });
      for (let start = 0; start < group.items.length; start += columns) {
        result.push({ type: 'media', items: group.items.slice(start, start + columns) });
      }
    }
    return result;
  }, [groups, columns]);

  const virtualizer = useVirtualizer({
    count: width > 0 ? rows.length : 0,
    getScrollElement: () => scrollRef.current,
    estimateSize: (index) => (rows[index]?.type === 'heading' ? HEADING_HEIGHT : tileSize + GAP),
    overscan: 4,
    paddingEnd: CAPSULE_SPACE,
  });

  // Row heights are exact, so they only need recomputing when the layout itself changes.
  useLayoutEffect(() => virtualizer.measure(), [virtualizer, rows, tileSize]);

  const rowOf = (id: string | undefined) =>
    rows.findIndex((row) => row.type === 'media' && row.items.some((item) => item.id === id));

  // Only a new selection scrolls. Live media updates must not pull the user back.
  useEffect(() => {
    if (!selected?.reveal) return;
    const index = rowOf(selected.id);
    if (index >= 0) virtualizer.scrollToIndex(index, { align: 'auto' });
  }, [selected]);

  useLibraryKeys(({ key }) => {
    if (!['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(key)) return false;
    const ordered = groups.flatMap((group) => group.items);
    const index = ordered.findIndex((item) => item.id === selected?.id);
    let next: MediaItem | undefined;
    if (index < 0) next = ordered[0];
    else if (key === 'ArrowLeft') next = ordered[index - 1];
    else if (key === 'ArrowRight') next = ordered[index + 1];
    else {
      const step = key === 'ArrowDown' ? 1 : -1;
      const start = rowOf(selected?.id);
      const current = rows[start];
      let target = start + step;
      while (rows[target]?.type === 'heading') target += step;
      const row = rows[target];
      if (current?.type === 'media' && row?.type === 'media') {
        const column = current.items.findIndex((item) => item.id === selected?.id);
        next = row.items[Math.min(column, row.items.length - 1)];
      }
    }
    if (next) onSelect(next.id, true);
    return true;
  });

  return (
    <div className="library-scroll" ref={scrollRef} onClick={clearOnEmptyClick(onSelect)}>
      <div className="virtual-canvas" style={{ height: virtualizer.getTotalSize() }}>
        {virtualizer.getVirtualItems().map(({ index, key, start }) => {
          const row = rows[index];
          if (!row) return null;
          return (
            <div key={key} className="virtual-row" style={{ transform: `translateY(${start}px)` }}>
              {row.type === 'heading' ? (
                <h2 className="date-heading">
                  {row.label}
                  <span className="tabular">{row.count.toLocaleString('en-US')}</span>
                </h2>
              ) : (
                <div className="media-row" style={{ '--columns': columns } as CSSProperties}>
                  {row.items.map((item) => (
                    <MediaTile
                      key={item.id}
                      item={item}
                      pick={picks.get(item.id)}
                      isSelected={item.id === selected?.id}
                      onSelect={onSelect}
                      onPreview={onPreview}
                    />
                  ))}
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}

const LIST_ROW_HEIGHT = 46;
const LIST_HEADER_HEIGHT = 36;

function StatusCell({ pick }: { pick: SelectionItem | undefined }) {
  return (
    <span className="cell-status" role="gridcell">
      {pick && isApprovedPick(pick) && <Check size={13} />}
      {pick?.status === 'ai_pick' && <Sparkle size={12} />}
      {pick ? STATUS_LABELS[pick.status] : '—'}
    </span>
  );
}

function MediaListRow({
  item,
  pick,
  isSelected,
  onSelect,
  onPreview,
}: {
  item: MediaItem;
  pick: SelectionItem | undefined;
  isSelected: boolean;
  onSelect: GalleryProps['onSelect'];
  onPreview: GalleryProps['onPreview'];
}) {
  const updatePickStatus = useMosaicStore((s) => s.updatePickStatus);
  const isApproved = !!pick && isApprovedPick(pick);
  const isRemoved = pick?.status === 'removed_by_user';
  return (
    <div
      className={`list-row ${isSelected ? 'is-selected' : ''} ${isRemoved ? 'is-removed' : ''}`}
      role="row"
      data-media
      aria-selected={isSelected}
      onClick={() => onSelect(item.id)}
      onDoubleClick={(event) => {
        if (!(event.target as Element).closest('.row-actions')) onPreview(item);
      }}
    >
      <span className="cell-name" role="gridcell">
        <Thumb media={item} size="badge" />
        <span className="cell-text" title={item.relativePath}>
          <span className="truncate">{item.filename}</span>
          {!isVisual(item.kind) && (
            <span className="cell-kind truncate">
              {formatTag(item)} · {KIND_LABELS[item.kind]}
            </span>
          )}
        </span>
      </span>
      <span role="gridcell">{formatShortDate(captureDate(item)) || '—'}</span>
      <span className="cell-number" role="gridcell">
        {formatDuration(item.durationSec) || '—'}
      </span>
      <span className="cell-number" role="gridcell">
        {formatBytes(item.sizeBytes)}
      </span>
      <StatusCell pick={pick} />
      <span className="row-actions">
        <button type="button" className="btn-quiet" onClick={() => onPreview(item)}>
          Preview
        </button>
        <button
          type="button"
          className="btn-icon"
          aria-label={`Approve ${item.filename}`}
          title="Approve (A)"
          aria-pressed={isApproved}
          onClick={() => void updatePickStatus(item, approveAction(pick))}
        >
          <Check size={15} />
        </button>
        <button
          type="button"
          className="btn-icon"
          aria-label={`${isRemoved ? 'Restore' : 'Remove'} ${item.filename}`}
          title={isRemoved ? 'Restore (X)' : 'Remove (X)'}
          disabled={!pick}
          onClick={() => pick && void updatePickStatus(pick, removeAction(pick))}
        >
          <X size={15} />
        </button>
      </span>
    </div>
  );
}

interface MediaListProps extends GalleryProps {
  sort: Sort;
  onSort: (sort: Sort) => void;
}

function MediaList({
  items,
  picks,
  selected,
  sort,
  onSort,
  onSelect,
  onPreview,
}: MediaListProps) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const virtualizer = useVirtualizer({
    count: items.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => LIST_ROW_HEIGHT,
    overscan: 10,
    paddingEnd: 24,
    // The sticky header sits above the rows inside the same scroller.
    scrollMargin: LIST_HEADER_HEIGHT,
    scrollPaddingStart: LIST_HEADER_HEIGHT,
  });

  useEffect(() => {
    if (!selected?.reveal) return;
    const index = items.findIndex((item) => item.id === selected.id);
    if (index >= 0) virtualizer.scrollToIndex(index, { align: 'auto' });
  }, [selected]);

  useLibraryKeys(({ key }) => {
    if (key !== 'ArrowUp' && key !== 'ArrowDown') return false;
    const index = items.findIndex((item) => item.id === selected?.id);
    const next = index < 0 ? items[0] : items[index + (key === 'ArrowDown' ? 1 : -1)];
    if (next) onSelect(next.id, true);
    return true;
  });

  const sortBy = (key: SortKey) => {
    if (sort.key === key) onSort({ key, direction: sort.direction === 1 ? -1 : 1 });
    // Names and statuses read best from the top. Dates and sizes start with the newest or largest.
    else onSort({ key, direction: key === 'name' || key === 'status' ? 1 : -1 });
  };

  return (
    <div
      className="library-scroll"
      ref={scrollRef}
      role="grid"
      aria-label="Media"
      aria-rowcount={items.length + 1}
      onClick={clearOnEmptyClick(onSelect)}
    >
      <div className="list-header" role="row">
        {COLUMNS.map(({ key, label, isNumber }) => {
          const isSorted = sort.key === key;
          return (
            <button
              key={key}
              type="button"
              role="columnheader"
              className={isNumber ? 'cell-number' : undefined}
              aria-pressed={isSorted}
              aria-sort={isSorted ? (sort.direction === 1 ? 'ascending' : 'descending') : 'none'}
              onClick={() => sortBy(key)}
            >
              {label}
            </button>
          );
        })}
      </div>
      <div className="virtual-canvas" style={{ height: virtualizer.getTotalSize() }}>
        {virtualizer.getVirtualItems().map(({ index, start }) => {
          const item = items[index];
          if (!item) return null;
          return (
            <div
              key={item.id}
              className="virtual-row"
              style={{ transform: `translateY(${start - LIST_HEADER_HEIGHT}px)` }}
            >
              <MediaListRow
                item={item}
                pick={picks.get(item.id)}
                isSelected={item.id === selected?.id}
                onSelect={onSelect}
                onPreview={onPreview}
              />
            </div>
          );
        })}
      </div>
    </div>
  );
}

/* ---------- Toolbar ---------- */

interface ToolbarProps {
  prefs: LibraryPrefs;
  count: number;
  device: DeviceInfo;
  onChange: (patch: Partial<LibraryPrefs>) => void;
}

function FilterButton({ prefs, count, onChange }: Omit<ToolbarProps, 'device'>) {
  const [open, setOpen] = useState(false);
  const { filters } = prefs;
  const activeCount = Object.values(filters).filter(Boolean).length;
  const update = (patch: Partial<Filters>) => onChange({ filters: { ...filters, ...patch } });

  return (
    <div className="menu-anchor">
      <button
        type="button"
        className="btn-quiet"
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={() => setOpen(true)}
      >
        {activeCount > 0 ? `Filter · ${activeCount}` : 'Filter'}
        <ChevronDown size={12} />
      </button>
      {open && (
        <Popover
          label="Filters"
          className="filter-popover library-filter"
          onClose={() => setOpen(false)}
        >
          <dl className="filter-grid">
            <dt>Resolution</dt>
            <dd>
              <button
                type="button"
                className="chip"
                aria-pressed={filters.only4k}
                onClick={() => update({ only4k: !filters.only4k })}
              >
                4K
              </button>
            </dd>
            <dt>Shape</dt>
            <dd>
              {SHAPES.map(([value, label]) => (
                <button
                  key={value}
                  type="button"
                  className="chip"
                  aria-pressed={filters.shape === value}
                  onClick={() => update({ shape: filters.shape === value ? null : value })}
                >
                  {label}
                </button>
              ))}
            </dd>
            <dt>Duration</dt>
            <dd>
              {LENGTHS.map(([value, label]) => (
                <button
                  key={value}
                  type="button"
                  className="chip"
                  aria-pressed={filters.length === value}
                  onClick={() => update({ length: filters.length === value ? null : value })}
                >
                  {label}
                </button>
              ))}
            </dd>
            <dt>Status</dt>
            <dd>
              {STATUSES.map(([value, label]) => (
                <button
                  key={label}
                  type="button"
                  className="chip"
                  aria-pressed={filters.status === value}
                  onClick={() => update({ status: value })}
                >
                  {label}
                </button>
              ))}
            </dd>
          </dl>
          <div className="popover-footer">
            <span className="tabular">{count.toLocaleString('en-US')} shown</span>
            <button
              type="button"
              className="link"
              disabled={activeCount === 0}
              onClick={() => onChange({ filters: NO_FILTERS })}
            >
              Clear
            </button>
          </div>
        </Popover>
      )}
    </div>
  );
}

const KINDS: readonly [LibraryPrefs['kind'], string][] = [
  ['all', 'All'],
  ['photo', 'Photos'],
  ['video', 'Videos'],
  ['audio', 'Audio'],
  ['other', 'Others'],
];

const compactCount = new Intl.NumberFormat('en-US', {
  notation: 'compact',
  maximumFractionDigits: 1,
});

/** Exact up to four digits, then `12.4K`, so the tabs keep their width. */
const formatTabCount = (count: number) =>
  count < 10_000 ? count.toLocaleString('en-US') : compactCount.format(count);

function LibraryToolbar({
  prefs,
  count,
  totals,
  device,
  onChange,
}: ToolbarProps & { totals: Totals }) {
  const folder = useMosaicStore((s) => (s.browseMode === 'folders' ? s.activeFolderPath : null));
  return (
    <div className="view-toolbar library-toolbar">
      <div className="segmented kind-tabs" role="group" aria-label="Media type">
        {KINDS.map(([kind, label]) => (
          <button
            key={kind}
            type="button"
            aria-pressed={prefs.kind === kind}
            onClick={() => onChange({ kind })}
          >
            {label}
            {totals[kind].count > 0 && <span>{formatTabCount(totals[kind].count)}</span>}
          </button>
        ))}
      </div>
      {folder && (
        <span className="breadcrumb truncate" title={`${device.name} › ${folder}`}>
          <span className="breadcrumb-device">{device.name} › </span>
          <b>{folder.split('/').pop()}</b>
        </span>
      )}
      <div className="toolbar-actions">
        <FilterButton prefs={prefs} count={count} onChange={onChange} />
        <div className="segmented" role="group" aria-label="Layout">
          <button
            type="button"
            aria-label="Grid"
            aria-pressed={prefs.mode === 'grid'}
            onClick={() => onChange({ mode: 'grid' })}
          >
            <LayoutGrid size={15} />
          </button>
          <button
            type="button"
            aria-label="List"
            aria-pressed={prefs.mode === 'list'}
            onClick={() => onChange({ mode: 'list' })}
          >
            <List size={15} />
          </button>
        </div>
        <button
          type="button"
          className="btn-icon"
          aria-label="Quick Inspector"
          title="Quick Inspector (I)"
          aria-pressed={prefs.showInspector}
          onClick={() => onChange({ showInspector: !prefs.showInspector })}
        >
          <Info size={16} />
        </button>
      </div>
    </div>
  );
}

/* ---------- Folder size ---------- */

/** One gray per kind, darkest for the least dense. Others is an outline, as in Storage. */
const SIZE_TONES: readonly [MediaKind, string, string][] = [
  ['photo', 'Photos', 'tone-1'],
  ['video', 'Videos', 'tone-2'],
  ['audio', 'Audio', 'tone-3'],
  ['other', 'Others', 'tone-hollow'],
];

const formatFiles = (count: number) =>
  `${count.toLocaleString('en-US')} ${count === 1 ? 'file' : 'files'}`;

interface SizeStripProps {
  totals: Totals;
  /** What the open tab and filters leave on screen. */
  shown: readonly MediaItem[];
  kind: LibraryPrefs['kind'];
  onKind: (kind: MediaKind) => void;
}

function SizeStrip({ totals, shown, kind, onKind }: SizeStripProps) {
  const shownBytes = useMemo(() => shown.reduce((sum, item) => sum + item.sizeBytes, 0), [shown]);
  const { all } = totals;
  const present = SIZE_TONES.filter(([id]) => totals[id].count > 0);
  const isPartial = shown.length !== all.count;

  return (
    <section className="size-strip" aria-label="Folder size">
      <p className="size-total">
        <b>{formatBytes(isPartial ? shownBytes : all.bytes)}</b>
        {isPartial ? ` shown of ${formatBytes(all.bytes)}` : ' total'} ·{' '}
        {isPartial && `${shown.length.toLocaleString('en-US')} of `}
        {formatFiles(all.count)}
      </p>
      <div className="size-legend" role="group" aria-label="Size by type">
        {present.map(([id, label, tone]) => (
          <button
            key={id}
            type="button"
            title={`Show ${label.toLowerCase()} only`}
            aria-pressed={kind === id}
            onClick={() => onKind(id)}
          >
            <span className={`legend-swatch ${tone}`} />
            {label} <b>{formatBytes(totals[id].bytes)}</b> (
            {totals[id].count.toLocaleString('en-US')})
          </button>
        ))}
      </div>
      {all.bytes > 0 && (
        <div className="size-bar" aria-hidden>
          {present.map(
            ([id, , tone]) =>
              totals[id].bytes > 0 && (
                <span
                  key={id}
                  className={`${tone} ${kind === 'all' || kind === id ? '' : 'is-dimmed'}`}
                  style={{ flexGrow: (totals[id].bytes / all.bytes) * 100 }}
                />
              ),
          )}
        </div>
      )}
    </section>
  );
}

/* ---------- Capsule and inspector ---------- */

interface SelectedItemProps {
  item: MediaItem;
  pick: SelectionItem | undefined;
  onPreview: GalleryProps['onPreview'];
}

function ActionCapsule({
  item,
  pick,
  onPreview,
  onInfo,
}: SelectedItemProps & { onInfo: () => void }) {
  const updatePickStatus = useMosaicStore((s) => s.updatePickStatus);
  const isApproved = !!pick && isApprovedPick(pick);
  const duration = formatDuration(item.durationSec);
  return (
    <div className="capsule" role="toolbar" aria-label={`Actions for ${item.filename}`}>
      <span className="capsule-title">{item.filename}</span>
      {duration && <span className="capsule-meta">{duration}</span>}
      <span className="capsule-divider" />
      <button type="button" onClick={() => onPreview(item)}>
        Preview <kbd>Space</kbd>
      </button>
      <button
        type="button"
        aria-pressed={isApproved}
        onClick={() => void updatePickStatus(item, approveAction(pick))}
      >
        {isApproved ? STATUS_LABELS[pick.status] : 'Approve'} <kbd>A</kbd>
      </button>
      <button type="button" onClick={onInfo}>
        Info <kbd>I</kbd>
      </button>
    </div>
  );
}

function playbackNote(
  { kind }: MediaItem,
  device: DeviceInfo,
  pick: SelectionItem | undefined,
): string {
  if (pick?.pulledLocalPath) return `Copied to project · ${formatBytes(pick.sizeBytes)}`;
  if (kind === 'other') return 'Read-only on Device · 0 B Copied';
  if (device.status === 'mtp_fallback') return 'Buffers in .mosaic/temp_cache while playing';
  return 'Streaming Direct · 0 B Copied';
}

function InspectorDetails({
  item,
  pick,
  device,
  onPreview,
}: SelectedItemProps & { device: DeviceInfo }) {
  const { updatePickStatus, openPreview } = useMosaicStore((s) => ({
    updatePickStatus: s.updatePickStatus,
    openPreview: s.openPreview,
  }));
  const isApproved = !!pick && isApprovedPick(pick);
  const specs: [string, string | null | undefined][] = [
    ['Format', isVisual(item.kind) ? null : formatTag(item)],
    ['MIME type', item.kind === 'other' ? item.mimeType : null],
    ['Resolution', item.width && item.height ? `${item.width} × ${item.height}` : null],
    ['Codec', item.codec?.toUpperCase()],
    ['Frame rate', item.fps ? `${Number(item.fps.toFixed(2))} fps` : null],
    ['Duration', formatDuration(item.durationSec)],
    ['Size', formatBytes(item.sizeBytes)],
    item.kind === 'other'
      ? ['Modified', formatShortDate(item.modifiedAt ?? item.createdAt)]
      : ['Date', formatShortDate(captureDate(item))],
    ['Folder', item.folderPath],
  ];

  return (
    <>
      <button
        type="button"
        className="inspector-thumb"
        aria-label="Open Live Preview"
        onClick={() => onPreview(item)}
      >
        <Thumb media={item} size="tile" />
      </button>
      <div>
        <h2 className="inspector-title selectable">{item.filename}</h2>
        <p className="text-secondary text-sm">{playbackNote(item, device, pick)}</p>
      </div>
      {pick?.reason && <p className="text-secondary text-sm selectable">{pick.reason}</p>}
      {pick && pick.highlights.length > 0 && (
        <div className="chip-row">
          {pick.highlights.map(({ startSec, endSec, label }) => (
            <button
              key={`${startSec}-${endSec}`}
              type="button"
              className="chip"
              title={label || undefined}
              onClick={() => openPreview(item, startSec)}
            >
              <Play size={11} />
              {formatTimeRange(startSec, endSec)}
            </button>
          ))}
        </div>
      )}
      <dl className="spec-list">
        {specs.map(
          ([label, value]) =>
            value && (
              <SpecRow key={label} label={label}>
                {value}
              </SpecRow>
            ),
        )}
      </dl>
      <div className="inspector-actions">
        <button type="button" className="btn btn-primary" onClick={() => onPreview(item)}>
          Open Live Preview
        </button>
        <button
          type="button"
          className="btn"
          aria-pressed={isApproved}
          onClick={() => void updatePickStatus(item, approveAction(pick))}
        >
          {isApproved && <Check size={14} />}
          {isApproved ? STATUS_LABELS[pick.status] : 'Approve'}
        </button>
        <button
          type="button"
          className="btn"
          disabled={!pick}
          onClick={() => pick && void updatePickStatus(pick, removeAction(pick))}
        >
          {pick?.status === 'removed_by_user' ? 'Restore' : 'Remove'}
        </button>
      </div>
    </>
  );
}

function SpecRow({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt>{label}</dt>
      <dd>{children}</dd>
    </>
  );
}

/* ---------- Empty and device states ---------- */

interface EmptyStateProps {
  Icon?: LucideIcon;
  title: string;
  text?: string;
  children?: ReactNode;
}

function EmptyState({ Icon, title, text, children }: EmptyStateProps) {
  return (
    <div className="empty-state">
      {Icon && (
        <div className="empty-icon">
          <Icon size={48} />
        </div>
      )}
      <h1 className="empty-title">{title}</h1>
      {text && <p className="empty-text">{text}</p>}
      {children && <div className="empty-actions">{children}</div>}
    </div>
  );
}

function RefreshDevicesButton({ label }: { label: string }) {
  const refreshDevices = useMosaicStore((s) => s.refreshDevices);
  const [busy, setBusy] = useState(false);
  return (
    <button
      type="button"
      className="btn btn-primary"
      disabled={busy}
      onClick={async () => {
        setBusy(true);
        await refreshDevices();
        setBusy(false);
      }}
    >
      {busy ? 'Checking…' : label}
    </button>
  );
}

function NoDevice() {
  const addLocalFolder = useMosaicStore((s) => s.addLocalFolder);
  return (
    <EmptyState
      Icon={Usb}
      title="Connect a device"
      text="Plug in an iPhone, Android, or USB drive to browse without copying."
    >
      <RefreshDevicesButton label="Refresh Devices" />
      <button type="button" className="btn" onClick={() => void addLocalFolder()}>
        Browse Local Folder…
      </button>
    </EmptyState>
  );
}

function DeviceUnavailable({ device }: { device: DeviceInfo }) {
  if (device.status === 'locked') {
    const steps =
      device.kind === 'iphone'
        ? 'Unlock your iPhone and tap “Trust This Computer” to browse read-only.'
        : device.statusMessage || 'Unlock the device and allow access to browse read-only.';
    return (
      <EmptyState
        Icon={device.kind === 'volume' ? Lock : Smartphone}
        title={`Unlock ${device.name}`}
        text={`${steps} No files were modified.`}
      >
        <RefreshDevicesButton label="Retry Connection" />
      </EmptyState>
    );
  }
  const isGone = device.status === 'disconnected';
  return (
    <EmptyState
      Icon={isGone ? Unplug : TriangleAlert}
      title={isGone ? `${device.name} is disconnected` : `${device.name} can’t be read`}
      text={device.statusMessage || 'Reconnect the cable, then try again.'}
    >
      <RefreshDevicesButton label="Retry Connection" />
    </EmptyState>
  );
}

/* ---------- View ---------- */

function DeviceLibrary({ device }: { device: DeviceInfo }) {
  const {
    media,
    selection,
    loadingMedia,
    mediaError,
    alwaysShowDurations,
    folderKey,
    openPreview,
    updatePickStatus,
    refreshMedia,
  } = useMosaicStore((s) => ({
    media: s.media,
    selection: s.selection,
    loadingMedia: s.loadingMedia,
    mediaError: s.mediaError,
    alwaysShowDurations: s.settings.alwaysShowDurations,
    folderKey: `${s.activeDeviceId}:${s.browseMode}:${s.activeFolderPath}`,
    openPreview: s.openPreview,
    updatePickStatus: s.updatePickStatus,
    refreshMedia: s.refreshMedia,
  }));

  const [prefs, setPrefs] = useState(sessionPrefs);
  const [selected, setSelected] = useState<Selected | null>(null);
  const { kind, mode, filters, sort, showInspector } = prefs;

  const changePrefs = (patch: Partial<LibraryPrefs>) => {
    sessionPrefs = { ...prefs, ...patch };
    setPrefs(sessionPrefs);
  };

  const picks: PickMap = useMemo(
    () => new Map((selection?.items ?? []).map((item) => [item.mediaId, item])),
    [selection],
  );
  const filtered = useMemo(
    () =>
      media.filter((item) => (kind === 'all' || item.kind === kind) && matches(item, filters, picks)),
    [media, kind, filters, picks],
  );
  const totals = useMemo(() => tallyMedia(media), [media]);
  // The grid orders by date itself.
  const items = useMemo(
    () => (mode === 'list' ? sortMedia(filtered, sort, picks) : filtered),
    [mode, filtered, sort, picks],
  );

  const current = items.find((item) => item.id === selected?.id);
  const currentPick = current && picks.get(current.id);

  const select: GalleryProps['onSelect'] = (id, reveal = false) =>
    setSelected(id === null ? null : { id, reveal });
  const preview = (item: MediaItem) => {
    select(item.id);
    openPreview(item);
  };

  useLibraryKeys((event) => {
    switch (event.key.toLowerCase()) {
      case ' ':
        if (!current || isOnOtherControl(event)) return false;
        preview(current);
        return true;
      case 'a':
        if (!current || event.repeat) return false;
        void updatePickStatus(current, approveAction(currentPick));
        return true;
      case 'x':
        if (!currentPick || event.repeat) return false;
        void updatePickStatus(currentPick, removeAction(currentPick));
        return true;
      case 'i':
        if (event.repeat) return false;
        changePrefs({ showInspector: !showInspector });
        return true;
      case 'escape':
        if (showInspector) changePrefs({ showInspector: false });
        else select(null);
        return true;
      default:
        return false;
    }
  });

  const gallery: GalleryProps = { items, picks, selected, onSelect: select, onPreview: preview };
  let content;
  if (mediaError) {
    content = (
      <EmptyState Icon={TriangleAlert} title="This device can’t be read right now" text={mediaError}>
        <button type="button" className="btn btn-primary" onClick={() => void refreshMedia()}>
          Try Again
        </button>
      </EmptyState>
    );
  } else if (media.length === 0) {
    content = loadingMedia ? (
      <EmptyState title={`Reading ${device.name}`} text="Large libraries can take a moment." />
    ) : (
      <EmptyState title="No files here" text="Try another folder or device." />
    );
  } else if (items.length === 0) {
    content = (
      <EmptyState title="Nothing here matches">
        <button
          type="button"
          className="btn"
          onClick={() => changePrefs({ kind: 'all', filters: NO_FILTERS })}
        >
          Show Everything
        </button>
      </EmptyState>
    );
  } else if (mode === 'grid') {
    content = <MediaGrid key={folderKey} {...gallery} />;
  } else {
    content = (
      <MediaList
        key={folderKey}
        {...gallery}
        sort={sort}
        onSort={(next) => changePrefs({ sort: next })}
      />
    );
  }

  return (
    <>
      <LibraryToolbar
        prefs={prefs}
        count={items.length}
        totals={totals}
        device={device}
        onChange={changePrefs}
      />
      {media.length > 0 && !mediaError && (
        <SizeStrip
          totals={totals}
          shown={filtered}
          kind={kind}
          onKind={(next) => changePrefs({ kind: next })}
        />
      )}
      {device.status === 'mtp_fallback' && (
        <p className="notice-line truncate">
          Browsing over MTP. Playing a clip buffers just that file in .mosaic/temp_cache/ and
          clears it on close.
        </p>
      )}
      <div
        className={`split library-stage ${showInspector ? 'has-inspector' : ''} ${alwaysShowDurations ? '' : 'hide-durations'}`}
      >
        <div className="library-pane">
          {content}
          {current && mode === 'grid' && !showInspector && (
            <ActionCapsule
              item={current}
              pick={currentPick}
              onPreview={preview}
              onInfo={() => changePrefs({ showInspector: true })}
            />
          )}
        </div>
        {showInspector && (
          <aside className="drawer quick-inspector" aria-label="Quick Inspector">
            {current ? (
              <InspectorDetails
                item={current}
                pick={currentPick}
                device={device}
                onPreview={preview}
              />
            ) : (
              <p className="text-secondary text-sm">Select a file to see its details.</p>
            )}
          </aside>
        )}
      </div>
    </>
  );
}

export function LibraryView() {
  const device = useMosaicStore(selectActiveDevice);
  if (!device) return <NoDevice />;
  if (device.status === 'ready' || device.status === 'mtp_fallback') {
    return <DeviceLibrary device={device} />;
  }
  return <DeviceUnavailable device={device} />;
}
