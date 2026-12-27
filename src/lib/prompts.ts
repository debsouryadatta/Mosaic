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
}

/** Device names and paths are user-controlled: keep each one on a single line. */
const inline = (value: string) => value.replace(/\s+/g, ' ').trim();

const CURATION_BRIEFS: Record<Exclude<PromptPresetId, 'render_picks'>, string> = {
  reel_30s: 'Make one 30s Reel, 9:16, with the hook in the first 3 seconds.',
  short_60s: 'Make one 60s Short, 9:16, with two story turns and a clean loop.',
  full_film: 'Make a 5 to 7 minute film, 16:9 4K, grouped by place with natural sound.',
};

function sourcesLine(deviceNames: readonly string[]): string {
  const names = deviceNames.map(inline).filter(Boolean);
  return names.length > 0
    ? `Connected devices: ${names.join(', ')}.`
    : 'No device is connected right now. Run a device check before you start.';
}

function renderLine(approvedCount: number): string {
  if (approvedCount <= 0) {
    return 'No picks are approved in .mosaic/selection.json yet. Stop and ask me to approve some before you render.';
  }
  const picks = approvedCount === 1 ? 'the 1 pick' : `the ${approvedCount} picks`;
  return `Render ${picks} I approved in .mosaic/selection.json. Follow my notes and the storyboard order.`;
}

/** Builds the plain-text prompt that the Copy Prompt sheet shows and copies. */
export function buildAgentPrompt(preset: PromptPresetId, context: PromptContext): string {
  const open = `Open ${inline(context.workspacePath)} and follow AGENTS.md.`;
  const scope = context.filterScope ? inline(context.filterScope) : '';

  const paragraphs =
    preset === 'render_picks'
      ? [
          open,
          renderLine(context.approvedCount),
          `${sourcesLine(context.deviceNames)} Devices are read-only. Copy only the ranges you need into .mosaic/temp_cache.`,
          'Save a new version to .mosaic/output, then clear .mosaic/temp_cache.',
        ]
      : [
          open,
          CURATION_BRIEFS[preset],
          `${sourcesLine(context.deviceNames)} Devices are read-only. Check every video end to end through media-bridge.`,
          ...(context.approvedCount > 0
            ? [
                `I have already approved ${context.approvedCount} ${context.approvedCount === 1 ? 'pick' : 'picks'} in .mosaic/selection.json. Keep my choices and notes.`,
              ]
            : []),
          'Save picks to .mosaic/selection.json, then stop for my review.',
        ];

  if (scope) paragraphs.push(`Only use this footage: ${scope}.`);
  return paragraphs.join('\n\n');
}
