import { invoke, isTauri } from '@tauri-apps/api/core';
import { open } from '@tauri-apps/plugin-dialog';

export type DownloadState = 'queued' | 'preparing' | 'downloading' | 'pausing' | 'paused'
  | 'finalizing' | 'completed' | 'failed' | 'canceled' | 'retrying' | 'verifying';

export type Segment = { start: number; end: number; written: number };

export type Download = {
  id: string;
  url: string;
  fileName: string;
  directory: string;
  state: DownloadState;
  bytesWritten: number;
  totalBytes: number | null;
  speedBps: number;
  connections: number;
  error: string | null;
  /** Set by the engine when the server refused the saved link and a fresh one can resume it. */
  errorCode?: 'link_refresh_required' | null;
  addedAtMs?: number | null;
  completedAtMs?: number | null;
  segments: Segment[];
};

export type LinkProbe = {
  fileName: string;
  totalBytes: number | null;
  resumable: boolean;
  finalUrl: string;
};

export type AddRequest = {
  url: string;
  directory: string;
  fileName?: string;
  connections?: number;
};

export type IncomingDownload = {
  url: string;
  fileName: string | null;
  totalBytes: number | null;
  offerId: string | null;
  expiresAtMs: number | null;
  /** Only automatic captures have an existing browser download to resume. */
  captured?: boolean;
};

export type DownloadCommand = 'pause' | 'resume' | 'cancel';

/** Queue settings the engine owns and persists. */
export type EngineSettings = {
  maxActive: number;
  queueHeld: boolean;
  speedLimitBytesPerSecond: number | null;
};
export const MAX_ACTIVE = 20;
export type QueueMove = 'front' | 'back' | number;

const mb = 1_000_000;
const roundedUnits = new Intl.NumberFormat(undefined, { maximumFractionDigits: 0 });
const decimalUnits = new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 });
export const DEFAULT_REQUEST_LIMIT = 8;

export const native = isTauri();
export type RuntimePlatform = 'android' | 'ios' | 'desktop' | 'preview';

export function isPhone(platform: RuntimePlatform | undefined): boolean {
  return platform === 'android' || platform === 'ios';
}

let system: Promise<string> | undefined;
export function runtimeSystem(): Promise<string> {
  return system ??= native ? invoke<string>('runtime_platform') : Promise.resolve('preview');
}

export async function runtimePlatform(): Promise<RuntimePlatform> {
  if (!native) return 'preview';
  const platform = await runtimeSystem();
  return platform === 'android' || platform === 'ios' ? platform : 'desktop';
}

const samples: Download[] = [
  sample('1', 'fedora-workstation-43.iso', 'download.fedoraproject.org', 7100, [1, .82, .7, .88, .1, .56, .2, .7], 'downloading', 84.3),
  sample('2', 'blender-4.5.3-macos.dmg', 'download.blender.org', 991, [.76, .36, .1, .26], 'downloading', 12.4),
  sample('3', 'terrain-textures-v2.zip', 'assets.example.net', 3650, [0, 0, 0, 0], 'queued', 0),
  sample('4', 'field-recordings-winter.flac', 'media.example.net', 426, [1, .68, .1, .3], 'paused', 0),
  // A long name with no spaces: every surface that shows a name must wrap or truncate it.
  sample('10', 'Nature_Documentary_2019_10bit_HDR_2160p_x265_BluRay_UHD_DTS_HD_MA_REMUX_FINAL.mkv', 'media.example.net', 38400, [.2, .05, 0, 0], 'paused', 0),
  Object.assign(sample('5', 'reference-footage-4k.mp4', 'media.example.net', 1480, [1, 1, 1, 1], 'completed', 0), { completedAtMs: Date.now() - 42 * 60_000 }),
  sample('6', 'city-model-tiles.tar.zst', 'datasets.example.net', 2720, [.34, .05, 0, 0], 'failed', 0),
  Object.assign(sample('11', 'Conference_Recording_2026_Keynote_Session_Full_Length_Director_Cut_1080p_WEB-DL.mp4', 'media.example.net', 2210, [1, 1, 1, 1], 'completed', 0), { completedAtMs: Date.now() - 5 * 60_000 }),
  Object.assign(sample('7', 'sdk-reference.pdf', 'docs.example.net', 28.4, [1], 'completed', 0), { completedAtMs: Date.now() - 27 * 3_600_000 }),
  sample('9', 'design-assets-archive.zip', 'assets.example.net', 840, [0, 0, 0, 0], 'queued', 0),
  Object.assign(sample('8', 'game-assets-pack.7z', 'cdn.example.net', 5120, [.61, .44, .2, 0], 'failed', 0), { error: 'The server returned HTTP 403.', errorCode: 'link_refresh_required' as const }),
];
let previewSettings: EngineSettings = { maxActive: 3, queueHeld: false, speedLimitBytesPerSecond: null };

let lastSample = Date.now();

function sample(id: string, fileName: string, host: string, size: number, fractions: number[], state: DownloadState, rate: number): Download {
  const totalBytes = Math.round(size * mb);
  const segments = fractions.map((fraction, index) => {
    const start = Math.floor(totalBytes * index / fractions.length);
    const end = Math.floor(totalBytes * (index + 1) / fractions.length);
    return { start, end, written: Math.floor((end - start) * fraction) };
  });

  return {
    id,
    fileName,
    url: 'https://' + host + '/' + encodeURIComponent(fileName),
    directory: 'Downloads',
    state,
    bytesWritten: segments.reduce((sum, segment) => sum + segment.written, 0),
    totalBytes,
    speedBps: Math.floor(rate * mb),
    connections: state === 'downloading' ? segments.filter(segment => segment.written < segment.end - segment.start).length : 0,
    error: state === 'failed' ? 'The server stopped responding. Retry to continue from saved data.' : null,
    segments,
  };
}

function advanceSamples() {
  const now = Date.now();
  const seconds = Math.min(now - lastSample, 1600) / 1000;
  lastSample = now;

  if (!previewSettings.queueHeld && samples.filter(item => item.state === 'downloading').length < Math.min(previewSettings.maxActive, 2)) {
    const queued = samples.find(item => item.state === 'queued');
    if (queued) {
      queued.state = 'downloading';
      queued.speedBps = 18 * mb;
    }
  }

  for (const item of samples) {
    if (item.state !== 'downloading') continue;
    const incomplete = item.segments.filter(segment => segment.written < segment.end - segment.start);
    item.connections = incomplete.length;

    for (const segment of incomplete) {
      const increment = Math.floor(item.speedBps * seconds * .30 / incomplete.length);
      segment.written = Math.min(segment.end - segment.start, segment.written + increment);
    }

    item.bytesWritten = item.segments.reduce((sum, segment) => sum + segment.written, 0);
    if (item.bytesWritten === item.totalBytes) {
      item.state = 'completed';
      item.completedAtMs = Date.now();
      item.speedBps = 0;
      item.connections = 0;
    }
  }
}

export async function listDownloads(): Promise<Download[]> {
  if (native) return invoke('list_downloads');
  advanceSamples();
  return samples.map(item => ({ ...item, segments: item.segments.map(segment => ({ ...segment })) }));
}

export function sourceHost(url: string): string {
  try { return new URL(url).host; }
  catch { return url; }
}

export async function addDownload(request: AddRequest): Promise<Download> {
  if (native) return invoke('add_download', { request });

  const url = new URL(request.url);
  // Preview only: take a moment like a real link check, and refuse reserved .invalid hosts.
  await new Promise(resolve => { setTimeout(resolve, 900); });
  if (url.hostname.endsWith('.invalid')) throw new Error("Couldn't reach " + url.hostname + '.');
  const fileName = request.fileName ?? suggestedName(request.url) ?? 'download.bin';
  const count = Math.min(request.connections ?? DEFAULT_REQUEST_LIMIT, 64);
  const item = sample(crypto.randomUUID(), fileName, url.host, 1250, Array<number>(count).fill(0), 'queued', 0);
  Object.assign(item, { directory: request.directory, url: request.url });
  samples.unshift(item);
  return item;
}

let previewOfferShown = false;

export async function takeIncomingDownload(): Promise<IncomingDownload | null> {
  if (native) return invoke('take_incoming_download');
  // Preview only: index.html#offer shows one sample browser download.
  if (location.hash !== '#offer' || previewOfferShown) return null;
  previewOfferShown = true;
  return { url: 'https://releases.example.com/BodoDownload_0.1.0_x64-setup.exe', fileName: 'BodoDownload_0.1.0_x64-setup.exe', totalBytes: 4_622_886, offerId: 'preview', expiresAtMs: null, captured: true };
}

export function waitForBrowserOfferEnd(offerId: string): Promise<void> {
  return invoke('wait_for_browser_offer_end', { offerId });
}

export async function acceptBrowserDownload(offerId: string, request: AddRequest): Promise<Download | null> {
  if (native) return invoke('accept_browser_download', { offerId, request });
  // Preview only: the sample offer joins the sample queue like any other link.
  return addDownload(request);
}

export async function declineBrowserDownload(offerId: string): Promise<void> {
  if (native) await invoke('decline_browser_download', { offerId });
}

/** Removes a download from the list. With deleteFile, its output or partial file goes to the Trash. */
export async function removeDownload(id: string, deleteFile: boolean): Promise<void> {
  if (native) return invoke('remove_download', { id, deleteFile });
  const index = samples.findIndex(download => download.id === id);
  if (index >= 0) samples.splice(index, 1);
}

export async function getSettings(): Promise<EngineSettings> {
  if (native) return invoke<EngineSettings>('get_settings');
  return { ...previewSettings };
}

export async function setMaxActive(count: number): Promise<EngineSettings> {
  if (native) return invoke<EngineSettings>('set_max_active', { count });
  previewSettings = { ...previewSettings, maxActive: count };
  return { ...previewSettings };
}

export async function holdQueue(held: boolean): Promise<EngineSettings> {
  if (native) return invoke<EngineSettings>('hold_queue', { held });
  previewSettings = { ...previewSettings, queueHeld: held };
  return { ...previewSettings };
}

export async function setSpeedLimit(bytesPerSecond: number | null): Promise<EngineSettings> {
  if (native) return invoke<EngineSettings>('set_speed_limit', { bytesPerSecond });
  previewSettings = { ...previewSettings, speedLimitBytesPerSecond: bytesPerSecond };
  return { ...previewSettings };
}

/** Moves a queued download to the front, the back, or a position in the waiting queue. Returns the queue in order. */
export async function moveDownload(id: string, to: QueueMove): Promise<Download[]> {
  if (native) return invoke<Download[]>('move_download', { id, to });
  const waiting = samples.filter(item => item.state === 'queued');
  const item = waiting.find(entry => entry.id === id);
  if (!item) throw new Error('Only queued downloads can move.');
  const rest = waiting.filter(entry => entry !== item);
  const index = to === 'front' ? 0 : to === 'back' ? rest.length : Math.min(to, rest.length);
  rest.splice(index, 0, item);
  const slots = samples.flatMap((entry, at) => entry.state === 'queued' ? [at] : []);
  slots.forEach((at, order) => { samples[at] = rest[order]!; });
  return rest.map(entry => ({ ...entry }));
}

/** Reads a link's file name, size and resume support without downloading it. */
export async function probeLink(url: string): Promise<LinkProbe> {
  if (native) return invoke<LinkProbe>('probe_link', { url });
  await new Promise(resolve => { setTimeout(resolve, 500); });
  const parsed = new URL(url);
  if (parsed.hostname.endsWith('.invalid')) throw new Error('The server could not be reached.');
  const fileName = decodeURIComponent(parsed.pathname.split('/').filter(Boolean).pop() ?? '') || 'download';
  return { fileName, totalBytes: 1_480_000_000, resumable: !parsed.hostname.startsWith('noresume.'), finalUrl: parsed.href };
}

export async function replaceDownloadLink(id: string, url: string): Promise<Download> {
  if (native) return invoke('replace_download_link', { id, url });

  const item = samples.find(download => download.id === id);
  if (!item) throw new Error('The download could not be found.');
  await new Promise(resolve => { setTimeout(resolve, 600); });
  if (new URL(url).hostname.endsWith('.invalid')) throw new Error('The replacement link could not be verified against the saved file.');
  Object.assign(item, { url, state: 'queued', error: null });
  return item;
}

export async function changeDownload(command: DownloadCommand, id: string): Promise<Download> {
  if (native) return invoke(command + '_download', { id });

  const item = samples.find(download => download.id === id);
  if (!item) throw new Error('The download could not be found.');

  item.state = { pause: 'paused', resume: 'queued', cancel: 'canceled' }[command] as DownloadState;
  item.error = null;
  item.speedBps = 0;
  item.connections = 0;
  if (command === 'cancel') {
    item.bytesWritten = 0;
    item.segments = [];
  }
  return item;
}

export async function defaultDirectory(): Promise<string> {
  return native ? invoke('default_download_directory') : 'Downloads';
}

export async function chooseDirectory(): Promise<string | null> {
  if (!native) return null;
  const selected = await open({ directory: true, multiple: false, title: 'Choose a download folder' });
  return typeof selected === 'string' ? selected : null;
}

export async function revealDownload(id: string): Promise<void> {
  if (native) return invoke('show_download', { id });
}

export async function saveDownloadCopy(id: string): Promise<boolean> {
  return invoke('save_download_copy', { id });
}

export function suggestedName(address: string): string | undefined {
  try {
    const path = new URL(address).pathname;
    const parts = path.split('/').filter(Boolean);
    const part = parts[parts.length - 1];
    if (!part) return undefined;
    // eslint-disable-next-line no-control-regex -- Windows filenames cannot contain ASCII control characters.
    const name = decodeURIComponent(part).replace(/[<>:"/\\|?*\u0000-\u001f]/g, '-').slice(0, 180);
    return name === '.' || name === '..' ? undefined : name;
  } catch {
    return undefined;
  }
}

export function fileType(fileName: string): string {
  const dot = fileName.lastIndexOf('.');
  return dot >= 1 && dot < fileName.length - 1 ? fileName.slice(dot + 1, dot + 5).toUpperCase() : 'FILE';
}

export function units(bytes: number): string {
  const thresholds = [[1e12, 'TB'], [1e9, 'GB'], [1e6, 'MB'], [1e3, 'KB'], [1, 'B']] as const;
  const [divisor, suffix] = thresholds.find(([limit]) => bytes >= limit) ?? [1, 'B'];
  const value = bytes / divisor;
  const formatter = divisor === 1 || value >= 100 ? roundedUnits : decimalUnits;
  return formatter.format(value) + ' ' + suffix;
}

export function progress(item: Download): number | null {
  if (item.state === 'completed') return 100;
  if (!item.totalBytes) return null;
  return Math.min(99, Math.floor(item.bytesWritten * 100 / item.totalBytes));
}

export function eta(item: Download): string {
  if (!item.totalBytes || item.speedBps <= 0) return '';
  const seconds = Math.max(1, Math.ceil((item.totalBytes - item.bytesWritten) / item.speedBps));
  if (seconds < 60) return seconds + ' sec left';
  if (seconds < 3600) return Math.floor(seconds / 60) + ' min left';
  return Math.floor(seconds / 3600) + ' hr left';
}

export function coverage(item: Download, cells = 84): ('received' | 'writing' | 'remaining')[] {
  const { totalBytes, segments, bytesWritten } = item;
  if (!totalBytes) return [];
  const isDownloading = item.state === 'downloading';
  return Array.from({ length: cells }, (_, index) => {
    const position = totalBytes * (index + .5) / cells;
    if (item.state === 'completed') return 'received';
    if (!segments.length) return position < bytesWritten ? 'received' : 'remaining';
    const segment = segments.find(candidate => position >= candidate.start && position < candidate.end);
    if (!segment) return 'remaining';
    const receivedUntil = segment.start + segment.written;
    if (position < receivedUntil) return 'received';
    const nextCell = totalBytes / cells;
    return isDownloading && position < Math.min(segment.end, receivedUntil + nextCell) ? 'writing' : 'remaining';
  });
}

export function setSystemBars(background: string, dark: boolean): Promise<void> {
  return invoke('set_system_bars', { background, dark });
}
