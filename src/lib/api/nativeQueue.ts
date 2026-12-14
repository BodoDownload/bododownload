import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { Appearance } from '$lib/design/theme';

export type NativePanel =
  | { kind: 'settings' | 'ready' | 'fullApp' | 'select' }
  | { kind: 'add' | 'details'; value: string };

export type QueuePreferences = {
  enabled: boolean;
  themeId: string;
  appearance: Appearance;
  resolved: string;
  connections: number;
};

export function nativeQueuePreferences(settings: QueuePreferences | null = null) {
  return invoke<boolean>('native_queue_preferences', { settings });
}

export function returnToQueue() {
  return invoke<void>('return_to_queue');
}

// Listen before draining so a click during WebView startup cannot be lost.
export async function listenForPanels(show: (panel: NativePanel) => void) {
  async function read() {
    const request = await invoke<NativePanel | null>('take_native_panel');
    if (request) show(request);
  }
  const unlisten = await listen('native-queue-panel', () => { void read().catch(console.warn); });
  await read().catch(console.warn);
  return unlisten;
}
