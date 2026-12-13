// One place for every fact the pages repeat.
export const SITE = {
  url: 'https://bododownload.com',
  name: 'BodoDownload',
  slogan: 'Ink-credibly fast.',
  company: 'ByBodo Inc.',
  companyUrl: 'https://bybodo.com',
  email: 'info@bybodo.com',
  source: 'https://github.com/BodoDownload/bododownload',
  releases: 'https://github.com/BodoDownload/bododownload/releases',
  license: 'https://polyformproject.org/licenses/noncommercial/1.0.0',
};

// Match the release workflow's platforms input when building the static site.
// A package link should work without an API lookup or JavaScript in the browser.
const platforms = (import.meta.env.BODODOWNLOAD_PLATFORMS || 'windows,linux,android').split(',');
export const DOWNLOADS = [
  { os: 'windows', name: 'Windows', detail: '10 or 11 · x64 installer', file: 'BodoDownload-windows-x64-setup.exe' },
  { os: 'macos', name: 'macOS', detail: 'Apple silicon · disk image', file: 'BodoDownload-macos-arm64.dmg' },
  { os: 'linux', name: 'Linux', detail: 'ARM64 · Debian / Ubuntu', file: 'BodoDownload-linux-arm64.deb' },
  { os: 'android', name: 'Android', detail: 'ARM64 · APK', file: 'BodoDownload-android-arm64.apk' },
].map(item => ({ ...item, published: platforms.includes('all') || platforms.includes(item.os) }));

/**
 * Head-to-head speed test against Internet Download Manager. The landing page shows the race
 * only when these are real measurements: same file, same server, same machine, same connection,
 * median of five runs each. Leave it null until then; never fill in an estimate.
 */
export const IDM_BENCH: null | {
  file: string;
  machine: string;
  network: string;
  bodoSeconds: number;
  idmSeconds: number;
  idmVersion: string;
  measuredOn: string;
} = null;
