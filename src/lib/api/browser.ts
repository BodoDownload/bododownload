import { invoke } from '@tauri-apps/api/core';
import { native } from './downloads';

/** Browsers that can hand downloads to the app (desktop only). */
export type BrowserConnector = { browsers: string[]; folder: string | null; store: boolean };

export async function browserConnector(): Promise<BrowserConnector | null> {
  if (!native) return { browsers: ['Chrome', 'Opera GX'], folder: null, store: false };
  return invoke<BrowserConnector | null>('browser_connector');
}

export async function openExtensionPage(folder: boolean): Promise<void> {
  if (!native) { window.open('https://bododownload.com/#browser-extension', '_blank', 'noopener'); return; }
  await invoke('open_browser_extension_page', { folder });
}

/** Close the browser-download window; the app decides whether the main window shows. */
export async function offerWindowDone(accepted: boolean): Promise<void> {
  if (!native) { window.close(); return; }
  await invoke('offer_window_done', { accepted });
}
