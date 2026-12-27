/** Operating system names, shortcuts and copy. Pure functions, so tests can cover every platform. */
import type { SystemSummary } from '../types/mosaic';

export type Platform = 'macos' | 'linux' | 'windows';

export interface PlatformInfo {
  os: Platform;
  isMac: boolean;
  /** Prefix for shortcuts: `⌘K` on macOS, `Ctrl+K` elsewhere. */
  modKey: string;
  /** Goes between `modKey` and the key: `⌘⇧C` or `Ctrl+Shift+C`. */
  shiftKey: string;
  /** Name of the system file manager. */
  fileManager: string;
  revealLabel: string;
}

const PLATFORMS: Record<Platform, PlatformInfo> = {
  macos: {
    os: 'macos',
    isMac: true,
    modKey: '⌘',
    shiftKey: '⇧',
    fileManager: 'Finder',
    revealLabel: 'Reveal in Finder',
  },
  linux: {
    os: 'linux',
    isMac: false,
    modKey: 'Ctrl+',
    shiftKey: 'Shift+',
    fileManager: 'Files',
    revealLabel: 'Show in Files',
  },
  windows: {
    os: 'windows',
    isMac: false,
    modKey: 'Ctrl+',
    shiftKey: 'Shift+',
    fileManager: 'Explorer',
    revealLabel: 'Show in Explorer',
  },
};

/** Reads `macos`, `darwin`, `MacIntel`, `Win32`, `Linux x86_64` or a full user agent. */
function parsePlatform(text: string | null | undefined): Platform | null {
  if (!text) return null;
  // macOS first, because "darwin" contains "win".
  if (/mac|darwin/i.test(text)) return 'macos';
  if (/win/i.test(text)) return 'windows';
  if (/linux|x11/i.test(text)) return 'linux';
  return null;
}

function detectPlatform(): Platform {
  if (typeof navigator === 'undefined') return 'linux';
  return parsePlatform(navigator.platform) ?? parsePlatform(navigator.userAgent) ?? 'linux';
}

const detected = detectPlatform();

/** Prefers the system the backend reports. Until it answers, the web view's own answer is used. */
export const getPlatform = (reportedOs?: string | null): PlatformInfo =>
  PLATFORMS[parsePlatform(reportedOs) ?? detected];

/** `Apple Silicon arm64 · macOS 27.0.1`, `x86_64 · Ubuntu 26.04.1 LTS`. */
export function describeSystem({ arch, os, osVersion }: SystemSummary): string {
  const isMac = parsePlatform(os || osVersion) === 'macos';
  const isArm = arch === 'arm64' || arch === 'aarch64';
  return [isMac && isArm ? 'Apple Silicon arm64' : arch, osVersion].filter(Boolean).join(' · ');
}
