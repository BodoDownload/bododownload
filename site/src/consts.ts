// One place for every fact the pages repeat.
export const SITE = {
  url: 'https://bododownload.com',
  name: 'BodoDownload',
  slogan: 'Ink-credibly fast.',
  company: 'ByBodo Inc.',
  companyUrl: 'https://bybodo.com',
  email: 'info@bybodo.com',
  source: 'https://github.com/BodoDownload/bododownload',
  releases: 'https://github.com/BodoDownload/releases/releases',
};

// Each release also uploads these fixed names, so "latest" always points at the newest build.
const latest = `${SITE.releases}/latest/download`;
export const DOWNLOADS = [
  { os: 'windows', name: 'Windows', detail: '10 and 11 · 64-bit installer', file: 'BodoDownload-windows-x64-setup.exe' },
  { os: 'mac', name: 'macOS', detail: 'Apple silicon · disk image', file: 'BodoDownload-macos-arm64.dmg' },
  { os: 'linux', name: 'Linux', detail: 'ARM64 · .deb package', file: 'BodoDownload-linux-arm64.deb' },
  { os: 'android', name: 'Android', detail: '64-bit ARM · APK', file: 'BodoDownload-android-arm64.apk' },
].map((d) => ({ ...d, href: `${latest}/${d.file}` }));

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
