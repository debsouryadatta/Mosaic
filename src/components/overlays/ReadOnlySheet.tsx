import { FileLock2, HardDrive, Smartphone, Unplug, X, type LucideIcon } from 'lucide-react';
import { useMosaicStore } from '../../store/useMosaicStore';
import { useModalFocus } from '../common/ui';

const GUARANTEES: readonly { Icon: LucideIcon; title: string; text: string }[] = [
  {
    Icon: FileLock2,
    title: 'No write calls in the USB layer',
    text: 'The device adapters contain no write, delete, rename or move operations.',
  },
  {
    Icon: Smartphone,
    title: 'iPhone opens read-only',
    text: 'Photos and videos are read through AFC file handles opened in read mode.',
  },
  {
    Icon: HardDrive,
    title: 'Drives open read-only',
    text: 'Files under /Volumes are opened with read-only flags.',
  },
  {
    Icon: Unplug,
    title: 'Unplug anytime',
    text: 'Nothing is ever pending on the device. An interrupted copy is discarded on this Mac.',
  },
];

function Sheet() {
  const { setShowReadOnlySheet, setActiveView } = useMosaicStore((s) => ({
    setShowReadOnlySheet: s.setShowReadOnlySheet,
    setActiveView: s.setActiveView,
  }));
  const dialogRef = useModalFocus<HTMLDivElement>();
  const close = () => setShowReadOnlySheet(false);

  return (
    <div
      className="scrim"
      onMouseDown={(event) => event.target === event.currentTarget && close()}
    >
      <div
        ref={dialogRef}
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="read-only-title"
        tabIndex={-1}
      >
        <header className="modal-header">
          <h2 id="read-only-title" className="modal-title">
            Your devices are read-only
          </h2>
          <button type="button" className="btn-icon" aria-label="Close" onClick={close}>
            <X size={16} />
          </button>
        </header>
        <p className="modal-text">
          Mosaic streams from connected devices and never changes the files on them.
        </p>
        <ul className="guarantee-list">
          {GUARANTEES.map(({ Icon, title, text }) => (
            <li key={title}>
              <Icon size={18} />
              <div>
                <p className="group-row-title">{title}</p>
                <p className="group-row-detail">{text}</p>
              </div>
            </li>
          ))}
        </ul>
        <p className="group-row-detail">
          Only picks you approve are copied to this Mac.{' '}
          <button
            type="button"
            className="link"
            onClick={() => {
              close();
              setActiveView('storage');
            }}
          >
            See what is stored
          </button>
        </p>
      </div>
    </div>
  );
}

export function ReadOnlySheet() {
  return useMosaicStore((s) => s.showReadOnlySheet) && <Sheet />;
}
