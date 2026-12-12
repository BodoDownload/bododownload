import { invoke } from '@tauri-apps/api/core';
import { native } from './downloads';

/** Browsers that can hand downloads to the app (desktop only). */
export type BrowserConnector = { browsers: string[] };

export async function browserConnector(): Promise<BrowserConnector> {
  if (!native) return { browsers: ['Chrome', 'Opera GX'] };
  return invoke<BrowserConnector>('browser_connector');
}

export async function openExtensionPage(): Promise<void> {
  if (!native) { window.open('https://github.com/BodoDownload/releases/releases/latest', '_blank', 'noopener'); return; }
  await invoke('open_browser_extension_page');
}

/** Close the browser-download window; the app decides whether the main window shows. */
export async function offerWindowDone(accepted: boolean): Promise<void> {
  if (!native) { window.close(); return; }
  await invoke('offer_window_done', { accepted });
}
