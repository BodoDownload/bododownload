// Shared Flow logic: file kinds, sections, aggregate numbers and the wording rules
// from design/README.md ("Words and numbers").
import type { Download, DownloadState } from '$lib/api/downloads';
import type { Kind } from '$lib/design/theme';

const EXT: Record<string, Kind> = {};
const add = (kind: Kind, list: string) => list.split(' ').forEach(ext => { EXT[ext] = kind; });
add('video', 'mkv mp4 mov avi webm m4v wmv flv ts');
add('disk', 'iso dmg img vhd vhdx vmdk qcow2 appimage msi exe pkg deb rpm apk');
add('data', 'parquet csv json jsonl tsv sqlite db safetensors gguf bin h5 npy');
add('audio', 'flac mp3 wav m4a aac ogg opus aiff');
add('document', 'pdf doc docx epub txt md rtf odt xls xlsx ppt pptx');
add('archive', 'zip 7z rar tar gz tgz zst xz bz2');
add('image', 'jpg jpeg png gif heic webp avif tif tiff raw svg psd');

export const KIND_LABEL: Record<Kind, string> = {
  video: 'Video', disk: 'Disk image', data: 'Data', audio: 'Audio',
  document: 'Document', archive: 'Archive', image: 'Image', other: 'Other',
};

export function kindOf(fileName: string): Kind {
  const lower = fileName.toLowerCase();
  if (/\.tar\.(gz|zst|xz|bz2)$/.test(lower)) return 'archive';
  const dot = lower.lastIndexOf('.');
  return dot > 0 ? EXT[lower.slice(dot + 1)] ?? 'other' : 'other';
}

export type Section = 'active' | 'attention' | 'paused' | 'queued' | 'done';

const ACTIVE = new Set<DownloadState>(['preparing', 'downloading', 'pausing', 'finalizing', 'retrying', 'verifying']);

export function sectionOf(state: DownloadState): Section {
  if (ACTIVE.has(state)) return 'active';
  if (state === 'failed') return 'attention';
  if (state === 'paused') return 'paused';
  if (state === 'queued') return 'queued';
  return 'done';
}

/** A failure that a fresh link can fix: the server refused or forgot the old one. */
export function linkExpired(item: { state: string; error: string | null; errorCode?: string | null }) {
  if (item.state !== 'failed') return false;
  return item.errorCode === 'link_refresh_required' || /HTTP (401|403|404|410)\b/.test(item.error ?? '');
}

/** "Today 14:02", "Yesterday 18:40", "Tue 21:10", then "28 Nov". */
export function finishedText(ms: number | null | undefined, now = Date.now()): string {
  if (!ms) return '—';
  const at = new Date(ms);
  const time = at.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  const day = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const days = Math.round((day(new Date(now)) - day(at)) / 86_400_000);
  if (days <= 0) return `Today ${time}`;
  if (days === 1) return `Yesterday ${time}`;
  if (days < 7) return `${at.toLocaleDateString([], { weekday: 'short' })} ${time}`;
  return at.toLocaleDateString([], { day: 'numeric', month: 'short' });
}

export function isActive(state: DownloadState) {
  return ACTIVE.has(state);
}

/** "5 min", "about 2 h", "under a minute". */
export function timeLeft(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds <= 0) return '';
  if (seconds < 60) return 'under a minute';
  if (seconds < 3600) return Math.ceil(seconds / 60) + ' min';
  const hours = seconds / 3600;
  return hours < 10 ? 'about ' + (Math.round(hours * 2) / 2).toString().replace('.5', '½') + ' h' : 'about ' + Math.round(hours) + ' h';
}

/** Big header number, split so the unit can be set smaller. */
export function bigTime(seconds: number): { value: string; unit: string } {
  if (!Number.isFinite(seconds) || seconds <= 0) return { value: '', unit: '' };
  if (seconds < 60) return { value: '<1', unit: 'min' };
  if (seconds < 3600) return { value: String(Math.ceil(seconds / 60)), unit: 'min' };
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.round((seconds % 3600) / 60);
  return { value: hours + ':' + String(minutes).padStart(2, '0'), unit: 'h' };
}

const clock = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' });
export function finishClock(seconds: number): string {
  return Number.isFinite(seconds) && seconds > 0 ? clock.format(new Date(Date.now() + seconds * 1000)) : '';
}

export function secondsLeft(item: Download): number {
  if (!item.totalBytes || item.speedBps <= 0) return Infinity;
  return Math.max(1, (item.totalBytes - item.bytesWritten) / item.speedBps);
}

export type Totals = { speed: number; left: number; seconds: number; active: number; unknown: boolean };

export function totals(items: Download[]): Totals {
  const running = items.filter(item => isActive(item.state));
  const speed = running.reduce((sum, item) => sum + item.speedBps, 0);
  const pending = items.filter(item => isActive(item.state) || item.state === 'queued');
  const unknown = pending.some(item => item.totalBytes === null);
  const left = pending.reduce((sum, item) => sum + Math.max(0, (item.totalBytes ?? item.bytesWritten) - item.bytesWritten), 0);
  return { speed, left, seconds: speed > 0 ? left / speed : Infinity, active: running.length, unknown };
}

/** Keep the extension visible: "Conference Talks — …y 2.mkv". */
export function middleTruncate(name: string, max = 46): string {
  if (name.length <= max) return name;
  const dot = name.lastIndexOf('.');
  const tail = Math.max(8, dot > 0 ? name.length - dot + 4 : 8);
  return name.slice(0, max - tail - 1).trimEnd() + '…' + name.slice(name.length - tail);
}

export function prefersReducedMotion() {
  return matchMedia('(prefers-reduced-motion: reduce)').matches;
}
