export type PromptPresetId = 'reel_30s' | 'short_60s' | 'full_film' | 'render_picks';

export interface PromptPreset {
  id: PromptPresetId;
  label: string;
}

export const PROMPT_PRESETS: readonly PromptPreset[] = [
  { id: 'reel_30s', label: 'Reel 30s' },
  { id: 'short_60s', label: 'Short 60s' },
  { id: 'full_film', label: 'Full Film' },
  { id: 'render_picks', label: 'Render Picks' },
];

export interface PromptContext {
  /** Absolute path of the active workspace. */
  workspacePath: string;
  /** Names of the devices that are currently readable. */
  deviceNames: readonly string[];
  /** Human description of the active filter, e.g. `iPhone 16 Pro videos from DCIM/102APPLE`. */
  filterScope?: string | null;
  approvedCount: number;
  /** Lets the agent copy and render its own picks. Off when omitted: the agent stops for a review. */
  autoApprove?: boolean;
}

/** Device names and paths are user-controlled: keep each one on a single line. */
const inline = (value: string) => value.replace(/\s+/g, ' ').trim();

const CURATION_BRIEFS: Record<Exclude<PromptPresetId, 'render_picks'>, string> = {
  reel_30s: 'Propose picks for one 30s Reel, 9:16, with the hook in the first 3 seconds.',
  short_60s: 'Propose picks for one 60s Short, 9:16, with two story turns and a clean loop.',
  full_film: 'Propose picks for a 5 to 7 minute film, 16:9 4K, grouped by place with natural sound.',
};

function sourcesLine(deviceNames: readonly string[]): string {
  const names = deviceNames.map(inline).filter(Boolean);
  return names.length > 0
    ? `Connected devices include ${names.join(', ')}.`
    : 'No device is connected right now. Run a device check before you start.';
}

const TOOLS_LINE =
  'Run media-bridge check-tools first and install anything this job needs with the commands it returns.';

const READ_ONLY_LINE =
  'Devices are strictly read-only: never write, rename, delete or render anything on them.';

const REVIEW_LINE =
  'Publish .mosaic/selection.json through media-bridge write-selection. Run media-bridge clean-temp --workspace . and stop for my review in AI Picks. Do not approve, copy originals or render yet.';

const AUTO_APPROVE_LINES = [
  'Auto-approval is on, so do not stop for a manual review. Confirm it with media-bridge settings --workspace . and follow the manual review steps in AGENTS.md if autoApprove is false.',
  'Publish .mosaic/selection.json through media-bridge write-selection, which approves your picks and keeps the ones I removed out. Then run media-bridge pull-approved --workspace . and edit from the verified copies in .mosaic/selected_media/.',
  'Verify the edit and save it in .mosaic/output/. Finish with media-bridge clean-temp --workspace . even on failure.',
];

function renderLine(approvedCount: number, autoApprove: boolean): string {
  if (approvedCount <= 0) {
    return 'No picks are approved in .mosaic/selection.json yet. Stop and ask me to approve some before you render.';
  }
  const picks = approvedCount === 1 ? '1 pick' : `${approvedCount} picks`;
  const ready = autoApprove
    ? `${picks} ${approvedCount === 1 ? 'is' : 'are'} approved.`
    : `I selected ${picks}.`;
  return `${ready} Re-read .mosaic/selection.json and render only approved and added_by_user items. Follow my notes, highlights and storyboard order. If none remain, stop.`;
}

/** Builds the plain-text prompt that the Copy Prompt sheet shows and copies. */
export function buildAgentPrompt(preset: PromptPresetId, context: PromptContext): string {
  const open = `Open ${inline(context.workspacePath)} and follow AGENTS.md and the media-curator skill.`;
  const autoApprove = context.autoApprove ?? false;
  const scope = context.filterScope ? inline(context.filterScope) : '';
  if (preset === 'render_picks' && context.approvedCount <= 0) {
    return [open, renderLine(0, autoApprove)].join('\n\n');
  }

  const paragraphs =
    preset === 'render_picks'
      ? [
          open,
          renderLine(context.approvedCount, autoApprove),
          TOOLS_LINE,
          `${READ_ONLY_LINE} Run media-bridge pull-approved --workspace . and edit from verified copies in .mosaic/selected_media/. Use .mosaic/temp_cache/ for scratch files.`,
          'Verify the edit and save a new version in .mosaic/output/. Finish with media-bridge clean-temp --workspace . even on failure.',
        ]
      : [
          open,
          CURATION_BRIEFS[preset],
          TOOLS_LINE,
          `${sourcesLine(context.deviceNames)} ${READ_ONLY_LINE} Check every video in scope end to end through media-bridge. Report any gaps.`,
          ...(scope ? [`Limit the review to ${scope}.`] : []),
          ...(context.approvedCount > 0
            ? [
                `${context.approvedCount} ${context.approvedCount === 1 ? 'pick is' : 'picks are'} already approved in .mosaic/selection.json. Keep my choices and notes.`,
              ]
            : []),
          ...(autoApprove ? AUTO_APPROVE_LINES : [REVIEW_LINE]),
        ];

  return paragraphs.join('\n\n');
}
