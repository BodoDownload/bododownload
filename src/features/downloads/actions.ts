// Keep command eligibility independent of labels, icons and UI components.
// The preview has the same distinction between Resume all and retrying an
// explicit selection as the installed app.
import type { Download } from '$lib/api/downloads';

type Transfer = Pick<Download, 'id' | 'state' | 'error' | 'errorCode'>;
type Primary = 'pause' | 'resume' | 'retry' | 'fresh' | 'reveal';
export type FileAction = Primary | 'copy' | 'details' | 'toggle' | 'delete' | 'front' | 'back';
export type BulkCommand = 'pause' | 'resume';
export type SelectionAction = BulkCommand | 'clear' | 'delete';

export function primaryAction(item: Transfer): Primary | undefined {
  switch (item.state) {
    case 'preparing':
    case 'downloading':
    case 'queued':
    case 'retrying':
      return 'pause';
    case 'paused':
      return 'resume';
    case 'failed':
      return item.errorCode === 'link_refresh_required' || /HTTP (401|403|404|410)\b/.test(item.error ?? '')
        ? 'fresh' : 'retry';
    case 'completed':
      return 'reveal';
    case 'canceled':
    case 'verifying':
    case 'pausing':
    case 'finalizing':
      return undefined;
  }
}

export function canReplace(item: Transfer) {
  return item.state === 'failed' || item.state === 'paused';
}

export function removable(item: Transfer) {
  return item.state !== 'pausing' && item.state !== 'finalizing';
}

export function cancellable(item: Transfer) {
  return removable(item) && item.state !== 'completed' && item.state !== 'canceled';
}

export function canMove(item: Transfer, queued: readonly Transfer[], to: 'front' | 'back') {
  return item.state === 'queued' && queued.length > 1 && queued.at(to === 'front' ? 0 : -1)?.id !== item.id;
}

// A menu can outlive its snapshot. Re-read the current row and recheck the
// original command before dispatch, even when its replacement has the same icon.
export function actionTarget(action: FileAction, id: string, rows: readonly Download[], queued: readonly Download[]) {
  const item = rows.find(row => row.id === id);
  if (!item) return;
  switch (action) {
    case 'pause':
    case 'resume':
    case 'retry':
    case 'reveal':
      return primaryAction(item) === action ? item : undefined;
    case 'fresh':
      return canReplace(item) ? item : undefined;
    case 'delete':
      return removable(item) ? item : undefined;
    case 'front':
    case 'back':
      return canMove(item, queued, action) ? item : undefined;
    case 'toggle':
    case 'copy':
    case 'details':
      return item;
  }
}

export function bulkTargets(items: readonly Download[], scope: 'all' | 'selected', busy: ReadonlySet<string>) {
  const pause: Download[] = [], resume: Download[] = [], remove: Download[] = [];
  for (const item of items) {
    if (busy.has(item.id)) continue;
    const action = primaryAction(item);
    if (action === 'pause') pause.push(item);
    if (action === 'resume' || (scope === 'selected' && action === 'retry')) resume.push(item);
    if (scope === 'selected' && removable(item)) remove.push(item);
  }
  const shortcut: BulkCommand | undefined = pause.length ? 'pause' : resume.length ? 'resume' : undefined;
  return { pause, resume, remove, shortcut };
}

export type Targets = ReturnType<typeof bulkTargets>;

export function selectionCommands(targets: Targets) {
  const entries: { action: SelectionAction; label: string; kbd: string }[] = [];
  const count = (n: number) => n + (n === 1 ? ' download' : ' downloads');
  if (targets.pause.length) entries.push({ action: 'pause', label: 'Pause ' + count(targets.pause.length), kbd: 'Space' });
  if (targets.resume.length) entries.push({ action: 'resume', label: 'Resume ' + count(targets.resume.length), kbd: 'Space' });
  entries.push({ action: 'clear', label: 'Clear selection', kbd: 'Esc' });
  if (targets.remove.length) entries.push({ action: 'delete', label: 'Delete ' + count(targets.remove.length) + '…', kbd: 'Del' });
  return entries;
}

export function menuCommands(item: Transfer, queued: readonly Transfer[]): FileAction[] {
  const first = primaryAction(item);
  const actions: FileAction[] = first ? [first] : [];
  if (first !== 'fresh' && canReplace(item)) actions.push('fresh');
  if (canMove(item, queued, 'front')) actions.push('front');
  if (canMove(item, queued, 'back')) actions.push('back');
  actions.push('copy', 'details', 'toggle');
  if (removable(item)) actions.push('delete');
  return actions;
}

export function sheetCommands(item: Transfer): FileAction[] {
  const first = primaryAction(item);
  const actions: FileAction[] = ['toggle'];
  if (first) actions.push(first);
  actions.push('copy', 'details');
  if (removable(item)) actions.push('delete');
  return actions;
}

export function swipeCommand(item: Transfer, queued: readonly Transfer[]): FileAction {
  if (primaryAction(item) === 'reveal') return 'reveal';
  return canMove(item, queued, 'front') ? 'front' : 'copy';
}
