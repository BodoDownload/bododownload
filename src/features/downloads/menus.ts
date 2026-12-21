import type { Download } from '$lib/api/downloads';
import {
  IconCircleCheck, IconCopy, IconFolder, IconInfo, IconLink, IconPause, IconPlay, IconRetry,
  IconSave, IconToBack, IconToFront, IconTrash,
} from '$lib/icons';
import {
  menuCommands, selectionCommands, sheetCommands, swipeCommand,
  type FileAction, type SelectionAction, type Targets,
} from './actions';

type Invoke = (action: FileAction, item: Download) => void;
const icons = {
  pause: IconPause, resume: IconPlay, retry: IconRetry, fresh: IconLink, reveal: IconFolder,
  front: IconToFront, back: IconToBack, copy: IconCopy, details: IconInfo, toggle: IconCircleCheck,
  delete: IconTrash, clear: IconCircleCheck,
};
const labels = {
  pause: 'Pause', resume: 'Resume', retry: 'Retry', fresh: 'Use a fresh link…', reveal: 'Show in folder',
  front: 'Start next', back: 'Send to back', copy: 'Copy link', details: 'Details', toggle: 'Select', delete: 'Delete…',
};
const short: Partial<Record<FileAction, string>> = {
  fresh: 'Fresh link', reveal: 'Folder', front: 'Next', copy: 'Link', delete: 'Delete',
};

function icon(action: FileAction, phoneStorage: boolean) {
  return action === 'reveal' && phoneStorage ? IconSave : icons[action];
}

function separated<T extends { danger: boolean }>(items: T[]) {
  return items.flatMap<T | 'separator'>(item => item.danger ? ['separator', item] : [item]);
}

export function contextMenu(item: Download, queued: Download[], phoneStorage: boolean, selected: boolean, invoke: Invoke) {
  return separated(menuCommands(item, queued).map(action => ({
    icon: icon(action, phoneStorage),
    label: action === 'reveal' && phoneStorage ? 'Save to Files…' : action === 'toggle' && selected ? 'Deselect' : labels[action],
    kbd: action === 'delete' ? 'Del' : action === 'pause' || action === 'resume' ? 'Space' : undefined,
    danger: action === 'delete',
    run: () => invoke(action, item),
  })));
}

export function selectionMenu(targets: Targets, invoke: (action: SelectionAction) => void) {
  return separated(selectionCommands(targets).map(({ action, label, kbd }) => ({
    label, kbd, icon: icons[action], danger: action === 'delete', run: () => invoke(action),
  })));
}

function mobileAction(action: FileAction, item: Download, phoneStorage: boolean, invoke: Invoke) {
  return {
    action, icon: icon(action, phoneStorage), danger: action === 'delete',
    label: action === 'reveal' && phoneStorage ? 'Save' : short[action] ?? labels[action],
    run: () => invoke(action, item),
  };
}

export function actionSheet(item: Download, phoneStorage: boolean, invoke: Invoke) {
  return sheetCommands(item).map(action => mobileAction(action, item, phoneStorage, invoke));
}

export function swipeActions(item: Download, queued: Download[], phoneStorage: boolean, invoke: Invoke) {
  return {
    lead: mobileAction(swipeCommand(item, queued), item, phoneStorage, invoke),
    trail: mobileAction('delete', item, phoneStorage, invoke),
  };
}
