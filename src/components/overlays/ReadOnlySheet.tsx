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
    text: 'Every file is read through AFC file handles opened in read mode.',
  },
  {
    Icon: HardDrive,
    title: 'Drives open read-only',
    text: 'External drives and cards (macOS /Volumes, Linux /media & /mnt, Windows removable drives) are opened with read-only flags.',
  },
  {
    Icon: Unplug,
    title: 'Disconnecting a device',
    text: 'Wait for copies to finish and safely eject drives before unplugging. An interruption discards the unfinished copy on this computer.',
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
          Mosaic keeps originals only after approval. Previews can use temporary space on this
          computer.{' '}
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
