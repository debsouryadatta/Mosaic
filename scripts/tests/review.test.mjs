import assert from 'node:assert/strict';
import test from 'node:test';
import { emit } from '@tauri-apps/api/event';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { runnerImport } from 'vite';

test('Approve All waits for note saves, retries safely and never pulls originals', async (t) => {
  // Run the real store with a simulated Tauri window and an in-memory selection.
  globalThis.window = globalThis;
  globalThis.isTauri = true;
  globalThis.document = { documentElement: { dataset: {} } };
  globalThis.matchMedia = () => ({ matches: false, addEventListener() {} });
  const statuses = ['ai_pick', 'removed_by_user', 'approved', 'added_by_user', 'ai_pick'];
  let file = { items: statuses.map((status, i) => ({ mediaId: String(i), status })) };
  const writes = [];
  let fail = true;
  mockIPC((command, args) => {
    switch (command) {
      case 'get_active_workspace': return { path: '/test' };
      case 'get_settings': return { theme: 'dark-pure' };
      case 'list_devices':
      case 'list_outputs':
      case 'list_recent_workspaces': return [];
      case 'get_selection': return file;
      case 'save_selection':
        writes.push('note');
        file = args.selection;
        return file;
      case 'pull_approved_media':
        writes.push('unexpected pull');
        throw new Error('Approval cannot pull files');
      case 'approve_pending':
        writes.push(args.mediaIds);
        if (fail) throw new Error('Save failed');
        file = { ...file, items: file.items.map((item) =>
          args.mediaIds.includes(item.mediaId) ? { ...item, status: 'approved' } : item,
        ) };
        return [file, args.mediaIds.length];
      default: return null;
    }
  }, { shouldMockEvents: true });
  t.after(clearMocks);
  const { module: store } = await runnerImport('./src/store/useMosaicStore.ts');
  await store.startMosaicStore();
  const state = store.getMosaicStore;
  t.after(() => state().dismissToast());
  const note = state().updatePickStatus('0', { type: 'note', note: 'Hold this shot' });
  const first = state().approveAllPicks();
  assert.equal(state().approvingAll, true);
  assert.equal(await state().approveAllPicks(), false);
  assert.equal(await note, true);
  assert.equal(await first, false);
  assert.equal(state().toast.tone, 'error');
  assert.equal(state().approvingAll, false);
  assert.deepEqual(state().selection.items.map(i => i.status), statuses);
  fail = false;
  assert.equal(await state().approveAllPicks(), true);
  assert.equal(await state().approveAllPicks(), false);
  assert.deepEqual(writes, ['note', ['0', '4'], ['0', '4']]);
  assert.equal(state().selection.items[0].userNote, 'Hold this shot');
  assert.deepEqual(store.selectPickCounts(state()), {
    total: 5, needsReview: 0, approved: 3, added: 1, removed: 1, selected: 4,
  });
});

test('settings changed by an agent reach the UI without dropping an unsaved change', async (t) => {
  globalThis.window = globalThis;
  globalThis.isTauri = true;
  globalThis.document = { documentElement: { dataset: {} } };
  globalThis.matchMedia = () => ({ matches: false, addEventListener() {} });
  let saved = { theme: 'dark-pure', autoApprove: true, tempWarningGb: 2 };
  let fail = false;
  let release;
  mockIPC(async (command, args) => {
    switch (command) {
      case 'get_active_workspace': return { path: '/test' };
      case 'get_settings': return saved;
      case 'update_settings':
        await new Promise((resolve) => { release = resolve; });
        if (fail) throw new Error('Save failed');
        saved = args.settings;
        return saved;
      case 'list_devices':
      case 'list_outputs':
      case 'list_recent_workspaces': return [];
      case 'get_selection': return { items: [{ mediaId: '1', status: 'approved' }] };
      default: return null;
    }
  }, { shouldMockEvents: true });
  t.after(clearMocks);
  const { module: store } = await runnerImport('./src/store/useMosaicStore.ts');
  const { module: { promptContext } } = await runnerImport('./src/components/common/actions.ts');
  await store.startMosaicStore();
  const state = store.getMosaicStore;
  t.after(() => state().dismissToast());
  assert.equal(state().settings.autoApprove, true);
  assert.equal(promptContext(state()).autoApprove, true);

  saved = { ...saved, autoApprove: false };
  await emit('settings:updated', saved);
  assert.equal(state().settings.autoApprove, false);
  assert.equal(promptContext(state()).autoApprove, false);

  // The user turns it on while an agent changes something else.
  const waitForSave = async () => { while (!release) await new Promise((r) => setTimeout(r)); };
  const save = state().updateSettings({ autoApprove: true });
  await waitForSave();
  await emit('settings:updated', { ...saved, tempWarningGb: 5 });
  assert.equal(state().settings.autoApprove, true);
  assert.equal(state().settings.tempWarningGb, 5);
  release();
  assert.equal(await save, true);
  assert.equal(state().settings.autoApprove, true);

  // A failed save goes back to what is on disk.
  fail = true;
  release = undefined;
  const failing = state().updateSettings({ autoApprove: false });
  assert.equal(state().settings.autoApprove, false);
  await waitForSave();
  release();
  assert.equal(await failing, false);
  assert.equal(state().settings.autoApprove, true);
});

test('review and render prompts keep separate permissions and scopes', async () => {
  const { module: { buildAgentPrompt } } = await runnerImport('./src/lib/prompts.ts');
  const context = { workspacePath: '/test', deviceNames: ['Camera'], filterScope: 'DCIM', approvedCount: 2 };
  const review = buildAgentPrompt('short_60s', context);
  assert.match(review, /DCIM/);
  assert.match(review, /write-selection/);
  assert.match(review, /clean-temp.*stop for my review/);
  const render = buildAgentPrompt('render_picks', context);
  assert.match(render, /pull-approved/);
  assert.match(render, /approved and added_by_user/);
  assert.doesNotMatch(render, /DCIM|write-selection/);
  assert.doesNotMatch(buildAgentPrompt('render_picks', { ...context, approvedCount: 0 }), /pull-approved/);
});

test('auto-approval decides whether the agent stops for a review', async () => {
  const { module: { buildAgentPrompt } } = await runnerImport('./src/lib/prompts.ts');
  const context = { workspacePath: '/test', deviceNames: ['Camera'], approvedCount: 0 };
  for (const preset of ['reel_30s', 'short_60s', 'full_film']) {
    const auto = buildAgentPrompt(preset, { ...context, autoApprove: true });
    assert.match(auto, /Auto-approval is on/);
    assert.match(auto, /write-selection[^]*pull-approved[^]*\.mosaic\/output\/[^]*clean-temp/);
    assert.doesNotMatch(auto, /stop for my review|Do not approve/);

    const manual = buildAgentPrompt(preset, { ...context, autoApprove: false });
    assert.match(manual, /clean-temp.*stop for my review/);
    assert.match(manual, /Do not approve, copy originals or render yet/);
    assert.doesNotMatch(manual, /pull-approved|Auto-approval is on/);
    assert.equal(manual, buildAgentPrompt(preset, context));

    for (const prompt of [auto, manual]) {
      assert.match(prompt, /media-bridge check-tools/);
      assert.match(prompt, /strictly read-only/);
    }
  }
  // Nothing approved means nothing to render, whatever the setting says.
  assert.doesNotMatch(
    buildAgentPrompt('render_picks', { ...context, autoApprove: true }),
    /pull-approved/,
  );
});

test('shortcuts, file manager names and system names follow the operating system', async () => {
  const { module: { getPlatform, describeSystem } } = await runnerImport('./src/lib/platform.ts');
  const labels = (os) => {
    const { isMac, modKey, revealLabel } = getPlatform(os);
    return [isMac, `${modKey}K`, revealLabel];
  };
  assert.deepEqual(labels('macos'), [true, '⌘K', 'Reveal in Finder']);
  assert.deepEqual(labels('darwin'), [true, '⌘K', 'Reveal in Finder']);
  assert.deepEqual(labels('linux'), [false, 'Ctrl+K', 'Show in Files']);
  assert.deepEqual(labels('windows'), [false, 'Ctrl+K', 'Show in Explorer']);
  assert.equal(getPlatform(undefined).os, { darwin: 'macos', win32: 'windows' }[process.platform] ?? 'linux');

  assert.equal(describeSystem({ arch: 'arm64', os: 'macos', osVersion: 'macOS 27.0.1' }), 'Apple Silicon arm64 · macOS 27.0.1');
  assert.equal(describeSystem({ arch: 'aarch64', osVersion: 'macOS 27.0.1' }), 'Apple Silicon arm64 · macOS 27.0.1');
  assert.equal(describeSystem({ arch: 'aarch64', os: 'linux', osVersion: 'Ubuntu 26.04.1 LTS' }), 'aarch64 · Ubuntu 26.04.1 LTS');
  assert.equal(describeSystem({ arch: 'arm64', os: 'windows', osVersion: 'Windows 11' }), 'arm64 · Windows 11');
  assert.equal(describeSystem({ arch: 'x86_64', os: 'linux', osVersion: 'Ubuntu 26.04.1 LTS' }), 'x86_64 · Ubuntu 26.04.1 LTS');
});

test('a short highlight shows distinct cut points', async () => {
  const { module: { formatTimeRange } } = await runnerImport('./src/lib/format.ts');
  assert.equal(formatTimeRange(9.5, 9.6), '00:09.5–00:09.6');
  assert.equal(formatTimeRange(59.9999, 61.125), '01:00–01:01.125');
});
