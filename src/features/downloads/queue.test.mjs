import assert from 'node:assert/strict';
import test from 'node:test';
import {
  actionTarget, bulkTargets, menuCommands, primaryAction, selectionCommands, sheetCommands, swipeCommand,
} from './actions.ts';
import { dragOrigin, groupState, keepsSpace, rangeOf, selectAll, toggleGroup, toggleRow } from '../../lib/ui/selection.ts';

const paused = { id: 'a', state: 'paused' };
const failed = { id: 'b', state: 'failed', error: 'Connection interrupted' };
const expired = { id: 'c', state: 'failed', errorCode: 'link_refresh_required' };
const completed = { id: 'd', state: 'completed' };
const running = { id: 'e', state: 'downloading' };
const waiting = { id: 'f', state: 'queued' };
const ids = rows => rows.map(item => item.id);

test('only a drag starting on blank space can draw a selection box', () => {
  const start = (...ancestors) => dragOrigin({
    closest: selectors => selectors.split(/,\s*/).find(selector => ancestors.includes(selector)) ?? null,
  });
  assert.equal(start('.rows', '.page'), 'space');
  for (const row of ['.row', '.trow']) {
    assert.equal(start(row, '[data-download-id]'), 'file');
    assert.equal(start('button', '.tile', row, '[data-download-id]'), 'file');
    assert.equal(start('.name', 'button', row, '[data-download-id]'), 'file');
    assert.equal(start('button', '.actions', row, '[data-download-id]'), 'control');
    assert.equal(start(':disabled', 'button', row, '[data-download-id]'), 'control');
  }
  for (const control of ['button', 'input', '.thead', '.section-head', '.row', '.selection-bar']) {
    assert.equal(start(control), 'control');
  }
});

test('Space keeps its meaning on a control reached with Tab, but not on a clicked row', () => {
  const inside = (...ancestors) => ({
    closest: selectors => selectors.split(/,\s*/).find(selector => ancestors.includes(selector)) ?? null,
  });
  const checkbox = inside('button', '.tile', '[data-download-id]');
  assert.equal(keepsSpace(checkbox, true), true);
  assert.equal(keepsSpace(checkbox, false), false);
  assert.equal(keepsSpace(inside('button', '.bar'), true), true);
  assert.equal(keepsSpace(inside('.page'), true), false);
});

test('the row, menu, sheet and dispatcher agree on every primary action', () => {
  for (const [row, action] of [
    [running, 'pause'], [waiting, 'pause'], [paused, 'resume'],
    [failed, 'retry'], [expired, 'fresh'], [completed, 'reveal'],
    [{ id: 'g', state: 'retrying' }, 'pause'], [{ id: 'h', state: 'preparing' }, 'pause'],
    [{ id: 'i', state: 'failed', error: 'The server returned HTTP 403.' }, 'fresh'],
  ]) {
    const queued = row === waiting ? [waiting] : [];
    assert.equal(primaryAction(row), action);
    assert.equal(menuCommands(row, queued)[0], action);
    assert.equal(sheetCommands(row)[1], action);
    assert.equal(actionTarget(action, row.id, [row], queued), row);
  }
  for (const state of ['pausing', 'finalizing', 'verifying', 'canceled']) {
    assert.equal(primaryAction({ state }), undefined);
  }
  assert.deepEqual(menuCommands(expired, []), ['fresh', 'copy', 'details', 'toggle', 'delete']);
  assert.deepEqual(sheetCommands(expired), ['toggle', 'fresh', 'copy', 'details', 'delete']);
});

test('mixed selections count only eligible targets and preserve engine order', () => {
  const busy = new Set(['busy']);
  const queue = [paused, failed, expired, completed, running, waiting, { id: 'busy', state: 'paused' }];
  const all = bulkTargets(queue, 'all', busy);
  assert.deepEqual(ids(all.resume), ['a']);
  assert.deepEqual(ids(all.pause), ['e', 'f']);
  const selected = bulkTargets(queue, 'selected', busy);
  assert.equal(selected.shortcut, 'pause');
  assert.deepEqual(ids(selected.pause), ['e', 'f']);
  assert.deepEqual(ids(selected.resume), ['a', 'b']);
  assert.deepEqual(selectionCommands(selected).map(entry => entry.label),
    ['Pause 2 downloads', 'Resume 2 downloads', 'Clear selection', 'Delete 6 downloads…']);
  const held = bulkTargets([paused, expired, completed], 'selected', busy);
  assert.equal(held.shortcut, 'resume');
  assert.equal(selectionCommands(held)[0].label, 'Resume 1 download');
  assert.equal(bulkTargets([expired, failed], 'all', busy).shortcut, undefined);
});

test('an open menu cannot target a finished, hidden or reclassified download', () => {
  const done = { ...running, state: 'completed' };
  assert.equal(actionTarget('pause', running.id, [done], []), undefined);
  assert.equal(actionTarget('resume', paused.id, [], []), undefined);
  assert.equal(actionTarget('resume', paused.id, [{ ...paused, state: 'failed' }], []), undefined);
  assert.equal(actionTarget('retry', expired.id, [expired], []), undefined);
  assert.equal(actionTarget('fresh', completed.id, [completed], []), undefined);
  assert.equal(actionTarget('delete', running.id, [{ ...running, state: 'pausing' }], []), undefined);
});

test('queue moves use the current queue ends for menu and swipe', () => {
  const second = { id: 's', state: 'queued' };
  const order = [waiting, second];
  assert.equal(swipeCommand(waiting, order), 'copy');
  assert.equal(swipeCommand(second, order), 'front');
  assert.equal(swipeCommand(completed, order), 'reveal');
  assert.ok(menuCommands(waiting, order).includes('back'));
  assert.ok(!menuCommands(second, order).includes('back'));
  assert.equal(actionTarget('front', second.id, order, [...order].reverse()), undefined);
});

test('range, group and select-all operations use visible order without mutating old selections', () => {
  const shown = [completed, running, paused];
  const selected = new Set([paused.id]);
  const range = toggleRow(selected, shown, paused.id, completed.id, true);
  assert.deepEqual(range.ids, new Set(['a', 'd', 'e']));
  assert.equal(range.anchor, 'a');
  assert.deepEqual([...selected], ['a']);
  assert.deepEqual(rangeOf(ids(shown), 'a', 'd'), ['d', 'e', 'a']);
  assert.equal(groupState(shown, selected), 'mixed');
  assert.equal(groupState(shown, range.ids), true);
  assert.deepEqual(toggleGroup([completed, paused], range.ids), new Set(['e']));
  assert.deepEqual(selectAll(shown, range.ids), new Set());
  assert.deepEqual(selectAll([completed], selected), new Set(['d']));
  const missing = toggleRow(selected, shown, 'gone', completed.id, true);
  assert.deepEqual(missing, { ids: new Set(['a', 'd']), anchor: 'd' });
});

test('select all and deselect all follow the filtered list', () => {
  const visible = [paused, completed];
  const hidden = new Set([running.id, completed.id]);
  const all = selectAll(visible, hidden);
  assert.deepEqual(all, new Set(ids(visible)));
  assert.equal(groupState(visible, all), true);
  assert.deepEqual(selectAll(visible, all), new Set());
  assert.deepEqual(selectAll([completed], hidden), new Set());
  assert.equal(groupState([], hidden), false);
  assert.deepEqual(selectAll([], hidden), new Set());
  assert.deepEqual([...hidden], [running.id, completed.id]);
});
