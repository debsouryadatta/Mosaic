import { useEffect, type ComponentType } from 'react';
import { Sidebar } from './components/layout/Sidebar';
import { StatusBar } from './components/layout/StatusBar';
import { Titlebar } from './components/layout/Titlebar';
import { CommandPalette } from './components/overlays/CommandPalette';
import { CopyPromptSheet } from './components/overlays/CopyPromptSheet';
import { LivePreviewModal } from './components/overlays/LivePreviewModal';
import { ReadOnlySheet } from './components/overlays/ReadOnlySheet';
import { AgentActivityView } from './components/views/AgentActivityView';
import { AiPicksView } from './components/views/AiPicksView';
import { HealthView } from './components/views/HealthView';
import { LibraryView } from './components/views/LibraryView';
import { OutputsView } from './components/views/OutputsView';
import { SelectedView } from './components/views/SelectedView';
import { SettingsView } from './components/views/SettingsView';
import { StorageView } from './components/views/StorageView';
import { WelcomeView } from './components/views/WelcomeView';
import { getMosaicStore, resolveTheme, selectPlatform, useMosaicStore } from './store/useMosaicStore';
// main.tsx loads tokens.css and app.css after this file, so overrides here need more specificity.
import './styles/views-b.css';
import type { ActiveView } from './types/mosaic';

const VIEWS: Record<ActiveView, ComponentType> = {
  welcome: WelcomeView,
  library: LibraryView,
  'ai-picks': AiPicksView,
  selected: SelectedView,
  outputs: OutputsView,
  storage: StorageView,
  agent: AgentActivityView,
  health: HealthView,
  settings: SettingsView,
};

/* ---------- Theme ---------- */

function useTheme(): void {
  const { ready, settings } = useMosaicStore((s) => ({ ready: s.ready, settings: s.settings }));

  useEffect(() => {
    // Until settings are loaded, keep the theme the store restored from the last launch.
    if (!ready) return;
    const apply = () =>
      document.documentElement.setAttribute('data-theme', resolveTheme(settings));
    apply();
    const systemDark = window.matchMedia('(prefers-color-scheme: dark)');
    systemDark.addEventListener('change', apply);
    return () => systemDark.removeEventListener('change', apply);
  }, [ready, settings]);
}

/* ---------- Keyboard ---------- */

/** Notes save on blur, and a field that is removed while focused does not reliably blur. */
function commitFocusedField(): void {
  if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
}

/** Closes the overlay on top. Returns false when none is open. */
function closeTopOverlay(): boolean {
  const store = getMosaicStore();
  if (store.showCommandPalette) store.setShowCommandPalette(false);
  else if (store.showReadOnlySheet) store.setShowReadOnlySheet(false);
  else if (store.showCopyPrompt) store.setShowCopyPrompt(false);
  else if (store.previewMedia) {
    commitFocusedField();
    store.closePreview();
  } else return false;
  return true;
}

function navigate(view: ActiveView): void {
  commitFocusedField();
  while (closeTopOverlay());
  getMosaicStore().setActiveView(view);
}

const VIEW_KEYS: Record<string, ActiveView> = {
  '1': 'library',
  '2': 'ai-picks',
  '3': 'selected',
  '4': 'outputs',
  '5': 'storage',
  ',': 'settings',
};

/**
 * Returns true when the key was used. Shortcuts use ⌘ on macOS and Ctrl elsewhere. ⌘H stays with
 * macOS, which uses it to hide the app.
 */
function handleShortcut(event: KeyboardEvent): boolean {
  if (event.key === 'Escape') return !event.isComposing && closeTopOverlay();
  const store = getMosaicStore();
  const { isMac } = selectPlatform(store);
  const modifier = isMac ? event.metaKey : event.ctrlKey;
  const otherModifier = isMac ? event.ctrlKey : event.metaKey;
  if (!modifier || otherModifier || event.altKey) return false;

  const key = event.key.toLowerCase();
  if (event.shiftKey) {
    if (key === 'h') navigate('health');
    else if (key === 'c') store.setShowCopyPrompt(true);
    else return false;
    return true;
  }
  const view = VIEW_KEYS[key];
  if (view) navigate(view);
  else if (key === 'k') store.setShowCommandPalette(!store.showCommandPalette);
  else return false;
  return true;
}

function useGlobalShortcuts(): void {
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (!handleShortcut(event)) return;
      event.preventDefault();
      event.stopPropagation();
    };
    // Capture, so an open overlay takes Escape before the view behind it.
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, []);
}

/* ---------- Toast ---------- */

function ToastMessage() {
  const { toast, besideSheet, dismissToast } = useMosaicStore((s) => ({
    toast: s.toast,
    besideSheet: s.showCopyPrompt,
    dismissToast: s.dismissToast,
  }));
  if (!toast) return null;
  return (
    <button
      key={toast.id}
      type="button"
      className={`toast toast-corner ${besideSheet ? 'is-beside-sheet' : ''}`}
      title="Dismiss"
      onClick={dismissToast}
    >
      <span role={toast.tone === 'error' ? 'alert' : 'status'}>{toast.message}</span>
    </button>
  );
}

/* ---------- App ---------- */

export default function App() {
  const { ready, activeView, previewOpen, sheetOpen, closePreview } = useMosaicStore((s) => ({
    ready: s.ready,
    activeView: s.activeView,
    previewOpen: s.previewMedia !== null,
    sheetOpen: s.showCopyPrompt || s.showCommandPalette || s.showReadOnlySheet,
    closePreview: s.closePreview,
  }));
  useTheme();
  useGlobalShortcuts();

  // The palette and status bar can change the view behind an open preview.
  useEffect(() => closePreview(), [activeView, closePreview]);

  // Until the first load settles, "welcome" only means that the workspace is not known yet.
  const View = !ready && activeView === 'welcome' ? null : VIEWS[activeView];

  return (
    <>
      <div className="app" inert={sheetOpen}>
        <Titlebar />
        <div className="app-body" inert={previewOpen}>
          <Sidebar />
          <main className="main">{View && <View />}</main>
        </div>
        <StatusBar />
        <LivePreviewModal />
      </div>
      <CopyPromptSheet />
      <ReadOnlySheet />
      <CommandPalette />
      <ToastMessage />
    </>
  );
}
