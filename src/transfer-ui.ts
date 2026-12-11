import { FolderOpen, Pause, Play, RotateCcw, Save } from '@lucide/svelte';
import { units, type DownloadState, type RuntimePlatform } from './downloads';

export const stateLabels: Record<DownloadState, string> = {
  queued: 'Queued',
  preparing: 'Preparing',
  downloading: 'Downloading',
  pausing: 'Pausing',
  paused: 'Paused',
  finalizing: 'Finalizing',
  completed: 'Completed',
  failed: 'Failed',
  canceled: 'Canceled',
  retrying: 'Retrying',
  verifying: 'Verifying',
};

export const busyStates = new Set<DownloadState>(['preparing', 'downloading', 'pausing', 'finalizing', 'retrying', 'verifying']);
export const pausableStates = new Set<DownloadState>(['queued', 'preparing', 'downloading', 'retrying']);
export const connectionChoices = [1, 2, 4, 8, 16];

export function primaryAction(state: DownloadState) {
  if (pausableStates.has(state)) return { command: 'pause', label: 'Pause', icon: Pause } as const;
  if (state === 'paused') return { command: 'resume', label: 'Resume', icon: Play } as const;
  if (state === 'failed') return { command: 'resume', label: 'Retry', icon: RotateCcw } as const;
}

export function completedAction(platform: RuntimePlatform | undefined) {
  if (platform === 'android') return { label: 'Save to Files…', icon: Save };
  if (platform === 'desktop' || platform === 'preview') return { label: 'Show in folder', icon: FolderOpen };
}

export function rateLabel(value: number) {
  return units(value) + '/s';
}

export function readError(error: unknown): string {
  if (error instanceof Error) return error.message;
  return typeof error === 'string' ? error : 'An unexpected error occurred.';
}
