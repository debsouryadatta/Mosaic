import type { MediaItem } from '../types/mosaic';

const LOCALE = 'en-US';
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;

const pad = (value: number) => String(value).padStart(2, '0');

/** `84.2` -> `01:24`, `3723` -> `1:02:03`. Unknown durations return an empty string. */
export function formatDuration(sec: number | null | undefined): string {
  if (sec == null || !Number.isFinite(sec) || sec < 0) return '';
  const total = Math.floor(sec);
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  return hours > 0
    ? `${hours}:${pad(minutes)}:${pad(seconds)}`
    : `${pad(minutes)}:${pad(seconds)}`;
}

/** Keep subsecond highlights distinct, including very short frame holds. */
function formatCutTime(sec: number): string {
  if (!Number.isFinite(sec) || sec < 0) return '';
  const ms = Math.round(sec * 1000);
  const fraction = String(ms % 1000).padStart(3, '0').replace(/0+$/, '');
  return formatDuration(ms / 1000) + (fraction ? `.${fraction}` : '');
}

export function formatTimeRange(start: number, end: number): string {
  return `${formatCutTime(start)}–${formatCutTime(end)}`;
}

const BYTE_UNITS = ['B', 'KB', 'MB', 'GB', 'TB'] as const;

function roundForUnit(value: number, unit: number): number {
  // Whole numbers below MB; otherwise about three significant digits (4.2 MB, 318 MB, 1.42 GB, 68.4 GB).
  let digits = 0;
  if (unit === 2) digits = value < 100 ? 1 : 0;
  else if (unit > 2) digits = value < 10 ? 2 : value < 100 ? 1 : 0;
  return Number(value.toFixed(digits));
}

/** Binary units, matching the design: `1524713390` -> `1.42 GB`, `0` -> `0 MB`. */
export function formatBytes(bytes: number | null | undefined): string {
  if (bytes == null || !Number.isFinite(bytes) || bytes <= 0) return '0 MB';
  let value = bytes;
  let unit = 0;
  // Compare the rounded value so 1023.9 MB becomes 1 GB instead of "1024 MB".
  while (roundForUnit(value, unit) >= 1024 && unit < BYTE_UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${roundForUnit(value, unit)} ${BYTE_UNITS[unit]}`;
}

function parseDate(iso: string | null | undefined): Date | null {
  if (!iso) return null;
  const date = new Date(iso);
  return Number.isNaN(date.getTime()) ? null : date;
}

const startOfDay = (date: Date) =>
  new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();

/** Whole calendar days between two local dates. Rounding absorbs 23h/25h DST days. */
const calendarDaysBetween = (from: Date, to: Date) =>
  Math.round((startOfDay(to) - startOfDay(from)) / (24 * HOUR));

/** `Dec 24`, or `Dec 24, 2025` when the date is not in the current year. */
export function formatShortDate(iso: string | null | undefined): string {
  const date = parseDate(iso);
  if (!date) return '';
  return date.toLocaleDateString(LOCALE, {
    month: 'short',
    day: 'numeric',
    year: date.getFullYear() === new Date().getFullYear() ? undefined : 'numeric',
  });
}

/** `just now`, `2m ago`, `3h ago`, `Yesterday`, `4d ago`, then a short date. */
export function formatRelativeTime(iso: string | null | undefined): string {
  const date = parseDate(iso);
  if (!date) return '';
  const now = new Date();
  const elapsed = now.getTime() - date.getTime();
  if (elapsed < MINUTE) return 'just now';
  if (elapsed < HOUR) return `${Math.floor(elapsed / MINUTE)}m ago`;
  const days = calendarDaysBetween(date, now);
  if (days === 0) return `${Math.floor(elapsed / HOUR)}h ago`;
  if (days === 1) return 'Yesterday';
  if (days < 7) return `${days}d ago`;
  return formatShortDate(iso);
}

export interface MediaDateGroup {
  /** Local calendar day as `YYYY-MM-DD`, or `unknown`. */
  key: string;
  label: string;
  items: MediaItem[];
}

const UNKNOWN_DATE_KEY = 'unknown';

function dayLabel(date: Date, now: Date): string {
  const days = calendarDaysBetween(date, now);
  if (days === 0) return 'Today';
  if (days === 1) return 'Yesterday';
  return date.toLocaleDateString(LOCALE, {
    weekday: 'long',
    month: 'short',
    day: 'numeric',
    year: date.getFullYear() === now.getFullYear() ? undefined : 'numeric',
  });
}

/** Groups by local calendar day, newest first. Items without a valid date come last. */
export function groupMediaByDate(items: readonly MediaItem[]): MediaDateGroup[] {
  const now = new Date();
  const dated = items
    .map((item) => ({ item, date: parseDate(item.createdAt) ?? parseDate(item.modifiedAt) }))
    .sort((a, b) => (b.date?.getTime() ?? -Infinity) - (a.date?.getTime() ?? -Infinity) || 0);

  const groups = new Map<string, MediaDateGroup>();
  for (const { item, date } of dated) {
    const key = date
      ? `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`
      : UNKNOWN_DATE_KEY;
    let group = groups.get(key);
    if (!group) {
      group = { key, label: date ? dayLabel(date, now) : 'Unknown date', items: [] };
      groups.set(key, group);
    }
    group.items.push(item);
  }
  return [...groups.values()];
}
