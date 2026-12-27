import { X } from 'lucide-react';
import { useEffect, useState } from 'react';
import { formatDuration } from '../../lib/format';
import { PROMPT_PRESETS, buildAgentPrompt, type PromptPresetId } from '../../lib/prompts';
import { selectPickCounts, useMosaicStore } from '../../store/useMosaicStore';
import {
  clearRequestedRevision,
  describeScope,
  getRequestedRevision,
  promptContext,
  type Revision,
} from '../common/actions';
import { AutoApproveToggle, CopyButton, Switch, useModalFocus } from '../common/ui';

function buildRevisionPrompt(workspacePath: string, revision: Revision, change: string): string {
  const at = revision.atSec >= 1 ? ` At ${formatDuration(revision.atSec)}:` : '';
  return [
    `Open ${workspacePath} and follow AGENTS.md and the media-curator skill.`,
    `Revise ${revision.file}.${at} ${change.trim() || '[describe the change]'}`,
    'Keep everything else as it is, including my notes and the storyboard order. Devices are read-only.',
    'Use only approved or user-added sources. Verify the new version and save it in .mosaic/output/ alongside the original. Finish with media-bridge clean-temp --workspace .',
  ].join('\n\n');
}

function Sheet() {
  // The prompt draws on most of the store, and the sheet is small enough to follow all of it.
  const store = useMosaicStore();
  const { setShowCopyPrompt, openWorkspace } = store;
  const workspacePath = store.workspace?.path;
  const scope = describeScope(store);
  const approved = selectPickCounts(store).selected;

  const [revision, setRevision] = useState(getRequestedRevision);
  const [change, setChange] = useState('');
  const [preset, setPreset] = useState<PromptPresetId>(approved > 0 ? 'render_picks' : 'reel_30s');
  const [filterOnly, setFilterOnly] = useState(false);
  const sheetRef = useModalFocus<HTMLElement>();
  const close = () => setShowCopyPrompt(false);

  // The request is for this opening of the sheet only.
  useEffect(() => clearRequestedRevision, []);

  const buildPrompt = () => {
    if (!workspacePath) return '';
    if (revision) return buildRevisionPrompt(workspacePath, revision, change);
    return buildAgentPrompt(preset, promptContext(store, filterOnly ? scope : null));
  };

  return (
    <div
      className="scrim sheet-scrim"
      onMouseDown={(event) => event.target === event.currentTarget && close()}
    >
      <aside
        ref={sheetRef}
        className="prompt-sheet"
        role="dialog"
        aria-modal="true"
        aria-label="Copy Prompt for T3 Code"
        tabIndex={-1}
      >
        <header className="modal-header">
          <h2 className="modal-title">Copy Prompt for T3 Code</h2>
          <button type="button" className="btn-icon" aria-label="Close" onClick={close}>
            <X size={16} />
          </button>
        </header>

        <div className="segmented segmented-boxed" role="group" aria-label="Prompt preset">
          {PROMPT_PRESETS.map(({ id, label }) => (
            <button
              key={id}
              type="button"
              aria-pressed={!revision && preset === id}
              onClick={() => {
                setPreset(id);
                setRevision(null);
              }}
            >
              {label}
            </button>
          ))}
        </div>

        {workspacePath ? (
          <>
            {revision && (
              <label className="revision-field">
                <span className="truncate">What should change in {revision.file}?</span>
                <textarea
                  className="textarea"
                  rows={3}
                  placeholder="Hold the sunset two beats longer"
                  value={change}
                  onChange={(event) => setChange(event.target.value)}
                />
              </label>
            )}
            <p className="prompt-text">{buildPrompt()}</p>
            {!revision && preset !== 'render_picks' && (
              <div className="prompt-approval">
                <AutoApproveToggle />
                <span className="text-secondary text-sm truncate">
                  {store.settings.autoApprove
                    ? 'The agent copies and renders on its own.'
                    : 'The agent stops for your review.'}
                </span>
              </div>
            )}
          </>
        ) : (
          <div className="prompt-text">
            <p className="text-secondary">
              Prompts point your agent at a project folder. Open one first.
            </p>
            <button
              type="button"
              className="btn prompt-open"
              onClick={() => {
                close();
                void openWorkspace();
              }}
            >
              Open Project…
            </button>
          </div>
        )}

        <footer className="prompt-footer">
          {!revision && preset !== 'render_picks' && (
            <div className="prompt-filter" title={scope ?? 'Open a device in the library first'}>
              <Switch
                label="Current device or folder only"
                checked={filterOnly && scope !== null}
                disabled={scope === null}
                onChange={setFilterOnly}
              />
              <span className="truncate">
                {store.browseMode === 'folders' && store.activeFolderPath ? 'This folder only' : 'This device only'}
              </span>
            </div>
          )}
          <CopyButton
            className="btn btn-primary push-right prompt-copy"
            disabled={!workspacePath || (revision ? !change.trim() : preset === 'render_picks' && (!approved || store.approvingAll))}
            getText={buildPrompt}
          >
            Copy Prompt
          </CopyButton>
        </footer>
      </aside>
    </div>
  );
}

export function CopyPromptSheet() {
  return useMosaicStore((s) => s.showCopyPrompt) && <Sheet />;
}
