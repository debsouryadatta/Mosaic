import {
  ChevronRight,
  CircleCheck,
  Film,
  Folder,
  HardDrive,
  Images,
  Lock,
  Plus,
  RefreshCw,
  Settings,
  Smartphone,
  Sparkle,
  Usb,
  type LucideIcon,
} from 'lucide-react';
import { useState, useSyncExternalStore, type CSSProperties } from 'react';
import { formatBytes } from '../../lib/format';
import { selectPickCounts, useMosaicStore } from '../../store/useMosaicStore';
import '../../styles/views-a.css';
import type { ActiveView, DeviceInfo, DeviceKind, FolderNode } from '../../types/mosaic';
import { isAgentActive } from './StatusBar';

/* ---------- Collapsed state, shared with the titlebar toggle ---------- */

let collapsed = false;
const collapsedListeners = new Set<() => void>();

function subscribeCollapsed(listener: () => void) {
  collapsedListeners.add(listener);
  return () => collapsedListeners.delete(listener);
}

export function toggleSidebar(): void {
  collapsed = !collapsed;
  collapsedListeners.forEach((listener) => listener());
}

export const useSidebarCollapsed = () => useSyncExternalStore(subscribeCollapsed, () => collapsed);

/* ---------- Navigation ---------- */

function Navigation() {
  const { activeView, picks, selected, outputs, localBytes, setActiveView } = useMosaicStore((s) => {
    const counts = selectPickCounts(s);
    return {
      activeView: s.activeView,
      picks: counts.total - counts.removed,
      selected: counts.selected,
      outputs: s.outputs.length,
      localBytes: s.storage?.totalLocalBytes,
      setActiveView: s.setActiveView,
    };
  });

  const rows: { view: ActiveView; label: string; Icon: LucideIcon; value?: string | number }[] = [
    { view: 'library', label: 'Library', Icon: Images },
    { view: 'ai-picks', label: 'AI Picks', Icon: Sparkle, value: picks },
    { view: 'selected', label: 'Selected', Icon: CircleCheck, value: selected },
    { view: 'outputs', label: 'Outputs', Icon: Film, value: outputs },
    { view: 'storage', label: 'Storage', Icon: HardDrive, value: formatBytes(localBytes) },
  ];

  return (
    <nav aria-label="Workspace">
      {rows.map(({ view, label, Icon, value }) => (
        <button
          key={view}
          type="button"
          className="nav-item"
          aria-current={activeView === view ? 'page' : undefined}
          onClick={() => setActiveView(view)}
        >
          <Icon size={16} />
          <span className="nav-label">{label}</span>
          {value !== undefined && <span className="nav-count">{value}</span>}
        </button>
      ))}
    </nav>
  );
}

/* ---------- Devices ---------- */

const DEVICE_ICONS: Record<DeviceKind, LucideIcon> = {
  iphone: Smartphone,
  android_adb: Smartphone,
  android_mtp: Smartphone,
  volume: Usb,
  local_folder: Folder,
};

function folderTitle({ name, path, itemCount, totalBytes }: FolderNode): string {
  const parts = [path || name, `${itemCount.toLocaleString('en-US')} items`];
  if (totalBytes != null) {
    parts.push(`${formatBytes(totalBytes)} (${totalBytes.toLocaleString('en-US')} bytes)`);
  }
  return parts.join(' · ');
}

function FolderBranch({ folders, depth }: { folders: FolderNode[]; depth: number }) {
  const { activePath, selectFolder } = useMosaicStore((s) => ({
    activePath: s.activeFolderPath,
    selectFolder: s.selectFolder,
  }));
  /** Only what the user toggled. Everything else follows the default below. */
  const [toggled, setToggled] = useState<Record<string, boolean>>({});

  return folders.map((folder) => {
    const hasChildren = folder.children.length > 0;
    const isOpen =
      toggled[folder.path] ?? (depth === 0 || !!activePath?.startsWith(`${folder.path}/`));
    return (
      <div key={folder.path}>
        <div className="folder-line" style={{ '--depth': depth } as CSSProperties}>
          <button
            type="button"
            className="folder-row"
            title={folderTitle(folder)}
            aria-current={folder.path === activePath || undefined}
            onClick={() => void selectFolder(folder.path)}
          >
            <span className="folder-name truncate">{folder.name}</span>
            <span className="folder-size">
              {folder.totalBytes == null
                ? folder.itemCount.toLocaleString('en-US')
                : formatBytes(folder.totalBytes)}
            </span>
          </button>
          {hasChildren && (
            <button
              type="button"
              className="folder-toggle"
              aria-label={`${isOpen ? 'Collapse' : 'Expand'} ${folder.name}`}
              aria-expanded={isOpen}
              onClick={() => setToggled({ ...toggled, [folder.path]: !isOpen })}
            >
              <ChevronRight size={12} />
            </button>
          )}
        </div>
        {hasChildren && isOpen && <FolderBranch folders={folder.children} depth={depth + 1} />}
      </div>
    );
  });
}

function ActiveDeviceBrowser() {
  const { browseMode, folders, setBrowseMode, setActiveView } = useMosaicStore((s) => ({
    browseMode: s.browseMode,
    folders: s.folders,
    setBrowseMode: s.setBrowseMode,
    setActiveView: s.setActiveView,
  }));

  const browse = (mode: typeof browseMode) => {
    setActiveView('library');
    void setBrowseMode(mode);
  };

  return (
    <>
      <div className="device-modes" role="group" aria-label="Browse by">
        <button type="button" aria-pressed={browseMode === 'all'} onClick={() => browse('all')}>
          All
        </button>
        <button
          type="button"
          aria-pressed={browseMode === 'folders'}
          onClick={() => browse('folders')}
        >
          Folders
        </button>
      </div>
      {browseMode === 'folders' && folders.length > 0 && (
        <div className="folder-tree">
          <FolderBranch folders={folders} depth={0} />
        </div>
      )}
    </>
  );
}

function DeviceRow({ device, isActive }: { device: DeviceInfo; isActive: boolean }) {
  const selectDevice = useMosaicStore((s) => s.selectDevice);
  const Icon = DEVICE_ICONS[device.kind];
  const canBrowse = device.status === 'ready' || device.status === 'mtp_fallback';

  return (
    <>
      <button
        type="button"
        className="nav-item device-row"
        title={device.statusMessage || `${device.name} · ${device.protocol} · Read-only`}
        aria-expanded={isActive}
        onClick={() => void selectDevice(device.id)}
      >
        <Icon size={16} />
        <span className="nav-label">{device.name}</span>
        {device.status === 'locked' && <Lock size={12} aria-label="Locked" />}
        {device.status === 'mtp_fallback' && <span className="device-tag">MTP</span>}
      </button>
      {isActive && canBrowse && <ActiveDeviceBrowser />}
    </>
  );
}

function Devices() {
  const [refreshing, setRefreshing] = useState(false);
  const { devices, activeDeviceId, refreshDevices, addLocalFolder } = useMosaicStore((s) => ({
    devices: s.devices,
    activeDeviceId: s.activeDeviceId,
    refreshDevices: s.refreshDevices,
    addLocalFolder: s.addLocalFolder,
  }));

  const refresh = async () => {
    setRefreshing(true);
    await refreshDevices();
    setRefreshing(false);
  };

  return (
    <section aria-label="Devices">
      <div className="sidebar-heading has-actions">
        DEVICES
        <button
          type="button"
          className="btn-icon btn-icon-sm"
          aria-label="Refresh devices"
          title="Refresh devices"
          disabled={refreshing}
          onClick={() => void refresh()}
        >
          <RefreshCw size={12} className={refreshing ? 'spin' : undefined} />
        </button>
      </div>
      {devices.length === 0 && <p className="sidebar-note">None connected</p>}
      {devices.map((device) => (
        <DeviceRow key={device.id} device={device} isActive={device.id === activeDeviceId} />
      ))}
      <button
        type="button"
        className="nav-item add-folder"
        title="Browse a local folder read-only"
        onClick={() => void addLocalFolder()}
      >
        <Plus size={16} />
        <span className="nav-label">Folder</span>
      </button>
    </section>
  );
}

/* ---------- Footer ---------- */

function SidebarFooter() {
  const { health, checkingHealth, agentStatus, setActiveView } = useMosaicStore((s) => ({
    health: s.health,
    checkingHealth: s.checkingHealth,
    agentStatus: s.agentStatus,
    setActiveView: s.setActiveView,
  }));

  const isReady = health !== null && health.requiredReady >= health.requiredTotal;
  const label = isReady
    ? 'System Ready'
    : health
      ? 'Needs Attention'
      : checkingHealth
        ? 'Checking System'
        : 'System Health';

  return (
    <div className="sidebar-footer">
      <button type="button" className="btn-quiet" onClick={() => setActiveView('health')}>
        <span className={`status-dot ${isReady ? '' : 'is-hollow'}`} />
        {label}
      </button>
      {isAgentActive(agentStatus) && (
        <button
          type="button"
          className="link-quiet nav-count"
          title="Agent is working. Show activity."
          onClick={() => setActiveView('agent')}
        >
          {Math.round(agentStatus.progressPercent)}%
        </button>
      )}
      <button
        type="button"
        className="btn-icon"
        aria-label="Settings"
        onClick={() => setActiveView('settings')}
      >
        <Settings size={16} />
      </button>
    </div>
  );
}

export function Sidebar() {
  const isCollapsed = useSidebarCollapsed();
  return (
    <aside className={`sidebar ${isCollapsed ? 'is-collapsed' : ''}`}>
      <div className="sidebar-scroll">
        <Navigation />
        <Devices />
      </div>
      <SidebarFooter />
    </aside>
  );
}
