import { useMosaicStore } from './store/useMosaicStore';

/** Placeholder shell. Wave 2 replaces this file with the real layout and views. */
export default function App() {
  const { ready, workspace, deviceCount, toast } = useMosaicStore((s) => ({
    ready: s.ready,
    workspace: s.workspace,
    deviceCount: s.devices.length,
    toast: s.toast,
  }));

  return (
    <div className="app">
      {/* Dragging needs data-tauri-drag-region: WKWebView ignores -webkit-app-region. */}
      <header className="titlebar" data-tauri-drag-region />
      <main className="main">
        <div className="empty-state">
          <img className="logo" src="/mosaic-rhythm.png" alt="" width={56} height={56} />
          <h1 className="empty-title">{workspace?.name ?? 'Mosaic'}</h1>
          <p className="empty-text">
            {ready ? `${deviceCount} devices connected` : 'Starting up'}
          </p>
        </div>
      </main>
      <footer className="statusbar">
        <span>Read-Only USB</span>
      </footer>
      {toast && (
        <div className="toast" role="status">
          {toast.message}
        </div>
      )}
    </div>
  );
}
