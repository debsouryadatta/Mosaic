/** Small controls shared by the Wave 2B views and overlays. */
import { ChevronRight } from 'lucide-react';
import {
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { getMosaicStore, useMosaicStore } from '../../store/useMosaicStore';

export const formatCount = (count: number, noun: string) =>
  `${count.toLocaleString('en-US')} ${noun}${count === 1 ? '' : 's'}`;

/* ---------- Focus ---------- */

/** Focuses `ref` when an overlay opens and gives focus back when it closes. */
export function useModalFocus<T extends HTMLElement>() {
  const ref = useRef<T>(null);
  const previous = useRef<Element | null>(null);

  useLayoutEffect(() => {
    previous.current ??= document.activeElement;
    ref.current?.focus({ preventScroll: true });
    return () => {
      // Wait until the page behind the overlay is interactive again.
      requestAnimationFrame(() => {
        const isFree = !document.activeElement || document.activeElement === document.body;
        if (isFree && previous.current instanceof HTMLElement) {
          previous.current.focus({ preventScroll: true });
        }
      });
    };
  }, []);

  return ref;
}

/* ---------- Copy ---------- */

export function useCopy(): [copied: boolean, copy: (text: string) => Promise<void>] {
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 1800);
    return () => clearTimeout(timer);
  }, [copied]);

  const copy = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
    } catch {
      getMosaicStore().showToast('Could not copy to the clipboard.', 'error');
    }
  };
  return [copied, copy];
}

interface CopyButtonProps {
  /** Read on click, so long prompts are only built when needed. */
  getText: () => string;
  className: string;
  disabled?: boolean;
  children: ReactNode;
}

export function CopyButton({ getText, className, disabled, children }: CopyButtonProps) {
  const [copied, copy] = useCopy();
  return (
    <button
      type="button"
      className={className}
      disabled={disabled}
      onClick={(event) => {
        event.stopPropagation();
        void copy(getText());
      }}
    >
      <span aria-live="polite">{copied ? 'Copied ✓' : children}</span>
    </button>
  );
}

/* ---------- Confirmation ---------- */

interface ConfirmButtonProps {
  label: string;
  confirmLabel?: string;
  className: string;
  /** Replaces the text until the button is armed. */
  icon?: ReactNode;
  /** Spoken name and tooltip, e.g. `Delete Reel_v2.mp4`. */
  description: string;
  disabled?: boolean;
  onConfirm: () => void;
}

/** The first click arms the button, the second one runs it. It disarms after four seconds. */
export function ConfirmButton({
  label,
  confirmLabel = `${label}?`,
  className,
  icon,
  description,
  disabled,
  onConfirm,
}: ConfirmButtonProps) {
  const [armed, setArmed] = useState(false);

  useEffect(() => {
    if (!armed) return;
    const timer = setTimeout(() => setArmed(false), 4000);
    return () => clearTimeout(timer);
  }, [armed]);

  return (
    <button
      type="button"
      className={`${className} ${armed ? 'is-armed' : ''}`}
      title={armed ? `Click again to ${description.toLowerCase()}` : description}
      aria-label={armed ? `Confirm: ${description}` : description}
      disabled={disabled}
      onBlur={() => setArmed(false)}
      onClick={(event) => {
        event.stopPropagation();
        if (!armed) return setArmed(true);
        // The second half of a double click is not a decision.
        if (event.detail > 1) return;
        setArmed(false);
        onConfirm();
      }}
    >
      {armed ? confirmLabel : (icon ?? label)}
    </button>
  );
}

interface ConfirmBarProps {
  title: string;
  children: ReactNode;
  confirmLabel: string;
  busy: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}

/** Inline confirmation for permanent deletes. Cancel is focused, so Enter is always safe. */
export function ConfirmBar({
  title,
  children,
  confirmLabel,
  busy,
  onConfirm,
  onCancel,
}: ConfirmBarProps) {
  const id = useId();
  const cancelRef = useModalFocus<HTMLButtonElement>();
  const barRef = useRef<HTMLDivElement>(null);

  // The whole question must be visible: not below the fold, and not under an earlier toast.
  useEffect(() => {
    getMosaicStore().dismissToast();
    barRef.current?.scrollIntoView({ block: 'nearest' });
  }, []);

  return (
    <div
      ref={barRef}
      className="confirm-bar"
      role="alertdialog"
      aria-labelledby={`${id}-title`}
      aria-describedby={`${id}-text`}
      onKeyDown={(event) => {
        if (event.key === 'Escape' && !busy) onCancel();
      }}
    >
      <div className="confirm-text">
        <p id={`${id}-title`} className="group-row-title">
          {title}
        </p>
        <p id={`${id}-text`} className="group-row-detail">
          {children}
        </p>
      </div>
      <button ref={cancelRef} type="button" className="btn" disabled={busy} onClick={onCancel}>
        Cancel
      </button>
      <button type="button" className="btn btn-primary" disabled={busy} onClick={onConfirm}>
        {busy ? 'Deleting…' : confirmLabel}
      </button>
    </div>
  );
}

/* ---------- Switch and disclosure ---------- */

interface SwitchProps {
  label: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}

export function Switch({ label, checked, disabled, onChange }: SwitchProps) {
  return (
    <button
      type="button"
      className="switch"
      role="switch"
      aria-label={label}
      aria-checked={checked}
      disabled={disabled}
      onClick={() => onChange(!checked)}
    />
  );
}

/** Compact view of the Auto-Approve setting, for the places where it changes what happens next. */
export function AutoApproveToggle() {
  const { autoApprove, updateSettings } = useMosaicStore((s) => ({
    autoApprove: s.settings.autoApprove,
    updateSettings: s.updateSettings,
  }));
  return (
    <button
      type="button"
      className="btn-quiet auto-approve"
      role="switch"
      aria-checked={autoApprove}
      aria-label="Auto-approve AI picks"
      title={
        autoApprove
          ? 'Agents approve their picks, copy originals and render without waiting. Click to review picks yourself.'
          : 'Agents stop and wait for your review. Click to let them approve their own picks.'
      }
      onClick={() => void updateSettings({ autoApprove: !autoApprove })}
    >
      <span className={`status-dot ${autoApprove ? '' : 'is-hollow'}`} />
      Auto-Approve: {autoApprove ? 'On' : 'Off'}
    </button>
  );
}

interface DisclosureProps {
  label: string;
  className?: string;
  children: ReactNode;
}

export function Disclosure({ label, className = '', children }: DisclosureProps) {
  const [open, setOpen] = useState(false);
  return (
    <div className={className}>
      <button
        type="button"
        className="disclosure"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        {label}
        <ChevronRight size={12} />
      </button>
      {open && children}
    </div>
  );
}
