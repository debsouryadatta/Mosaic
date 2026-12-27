import {
  Check,
  ChevronDown,
  Copy,
  FolderCog,
  FolderOpen,
  Lock,
  PanelLeft,
  Plus,
  Search,
} from 'lucide-react';
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { selectPlatform, useMosaicStore } from '../../store/useMosaicStore';
import '../../styles/views-a.css';
import { toggleSidebar, useSidebarCollapsed } from './Sidebar';

interface PopoverProps {
  label: string;
  className: string;
  onClose: () => void;
  children: ReactNode;
}

/** Closes on an outside click or Escape. Position it with `className` inside a `.menu-anchor`. */
export function Popover({ label, className, onClose, children }: PopoverProps) {
  const popoverRef = useRef<HTMLDivElement>(null);
  const close = useRef(onClose);
  useEffect(() => {
    close.current = onClose;
  });

  useEffect(() => {
    popoverRef.current?.focus({ preventScroll: true });
    // On the window, because focus leaves the popover when a focused button becomes disabled.
    // Capturing keeps Escape from also reaching the view's own shortcuts.
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.stopPropagation();
      close.current();
    };
    window.addEventListener('keydown', onKeyDown, { capture: true });
    return () => window.removeEventListener('keydown', onKeyDown, { capture: true });
  }, []);

  return (
    <>
      <div className="popover-backdrop" onClick={onClose} />
      <div
        ref={popoverRef}
        className={`popover ${className}`}
        role="dialog"
        aria-label={label}
        tabIndex={-1}
      >
        {children}
      </div>
    </>
  );
}

function WorkspaceMenu({ onClose }: { onClose: () => void }) {
  const { workspace, recents, defaultDir, revealLabel, openWorkspace, revealInFinder, showToast } =
    useMosaicStore((s) => ({
      revealLabel: selectPlatform(s).revealLabel,
      workspace: s.workspace,
      recents: s.recentWorkspaces,
      defaultDir: s.settings.defaultWorkspaceDir,
      openWorkspace: s.openWorkspace,
      revealInFinder: s.revealInFinder,
      showToast: s.showToast,
    }));

  const run = (action: () => unknown) => () => {
    onClose();
    void action();
  };

  const copyPath = async (path: string) => {
    try {
      await navigator.clipboard.writeText(path);
      showToast('Workspace path copied.');
    } catch {
      showToast('Could not copy the path.', 'error');
    }
  };

  return (
    <Popover label="Workspaces" className="workspace-menu" onClose={onClose}>
      {recents.length > 0 && (
        <>
          <p className="menu-heading">Recent Projects</p>
          {recents.slice(0, 6).map((recent) => {
            const isCurrent = recent.path === workspace?.path;
            return (
              <button
                key={recent.path}
                type="button"
                className="menu-item"
                title={recent.path}
                aria-current={isCurrent || undefined}
                onClick={run(() => !isCurrent && openWorkspace(recent.path))}
              >
                <span className="menu-icon">{isCurrent && <Check size={14} />}</span>
                <span className="truncate">{recent.name}</span>
              </button>
            );
          })}
          <div className="menu-separator" />
        </>
      )}
      <button type="button" className="menu-item" onClick={run(() => openWorkspace())}>
        <span className="menu-icon">
          <Plus size={14} />
        </span>
        New / Open Workspace…
      </button>
      <button
        type="button"
        className="menu-item"
        title={defaultDir}
        disabled={!defaultDir}
        onClick={run(() => openWorkspace(defaultDir))}
      >
        <span className="menu-icon">
          <FolderCog size={14} />
        </span>
        Open Project Workspace
      </button>
      {workspace && (
        <>
          <div className="menu-separator" />
          <button
            type="button"
            className="menu-item"
            onClick={run(() => revealInFinder(workspace.path))}
          >
            <span className="menu-icon">
              <FolderOpen size={14} />
            </span>
            {revealLabel}
          </button>
          <button type="button" className="menu-item" onClick={run(() => copyPath(workspace.path))}>
            <span className="menu-icon">
              <Copy size={14} />
            </span>
            Copy Workspace Path
          </button>
        </>
      )}
    </Popover>
  );
}

export function Titlebar() {
  const [menuOpen, setMenuOpen] = useState(false);
  const collapsed = useSidebarCollapsed();
  const { isMac, modKey } = useMosaicStore(selectPlatform);
  const { workspaceName, setShowCommandPalette, setShowReadOnlySheet, setShowCopyPrompt } =
    useMosaicStore((s) => ({
      workspaceName: s.workspace?.name,
      setShowCommandPalette: s.setShowCommandPalette,
      setShowReadOnlySheet: s.setShowReadOnlySheet,
      setShowCopyPrompt: s.setShowCopyPrompt,
    }));

  return (
    // WKWebView only drags from elements that carry the attribute, so the spacer needs it too.
    <header className={`titlebar ${isMac ? 'titlebar-inset' : ''}`} data-tauri-drag-region>
      <button
        type="button"
        className="btn-icon"
        aria-label={collapsed ? 'Show sidebar' : 'Hide sidebar'}
        onClick={toggleSidebar}
      >
        <PanelLeft size={16} />
      </button>
      <div className="menu-anchor">
        <button
          type="button"
          className="workspace-button"
          aria-haspopup="dialog"
          aria-expanded={menuOpen}
          onClick={() => setMenuOpen(true)}
        >
          <img className="logo" src="/mosaic-rhythm.png" alt="" width={18} height={18} />
          {workspaceName ?? 'Choose Workspace'}
          <ChevronDown className="chevron" size={12} />
        </button>
        {menuOpen && <WorkspaceMenu onClose={() => setMenuOpen(false)} />}
      </div>

      <div className="titlebar-spacer" data-tauri-drag-region />

      <button
        type="button"
        className="btn-quiet"
        aria-label="Search and commands"
        onClick={() => setShowCommandPalette(true)}
      >
        <Search size={14} />
        {modKey}K
      </button>
      <button type="button" className="btn-quiet" onClick={() => setShowReadOnlySheet(true)}>
        <Lock size={13} />
        Read-Only
      </button>
      <button
        type="button"
        className="btn btn-primary btn-sm"
        onClick={() => setShowCopyPrompt(true)}
      >
        Copy Prompt
      </button>
    </header>
  );
}
