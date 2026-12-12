import { units, type DownloadState } from '$lib/api/downloads';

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

export const pausableStates = new Set<DownloadState>(['queued', 'preparing', 'downloading', 'retrying']);

export function rateLabel(value: number) {
  return units(value) + '/s';
}

export function readError(error: unknown): string {
  if (error instanceof Error) return error.message;
  return typeof error === 'string' ? error : 'An unexpected error occurred.';
}
