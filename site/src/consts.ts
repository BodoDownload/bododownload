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
  { os: 'windows', name: 'Windows', choice: 'the x64 installer for Windows 10 or 11', detail: '10 or 11 · x64 installer', file: 'BodoDownload-windows-x64-setup.exe' },
  { os: 'macos', name: 'macOS', choice: 'the disk image for a Mac with Apple silicon', detail: 'Apple silicon · disk image', file: 'BodoDownload-macos-arm64.dmg' },
  { os: 'linux', name: 'Linux', choice: 'the ARM64 .deb package for Debian or Ubuntu', detail: 'ARM64 · Debian / Ubuntu', file: 'BodoDownload-linux-arm64.deb' },
  { os: 'android', name: 'Android', choice: 'the ARM64 APK for Android', detail: 'ARM64 · APK', file: 'BodoDownload-android-arm64.apk' },
].map(item => ({ ...item, published: platforms.includes('all') || platforms.includes(item.os) }));

// docs/windows-comparison.md records the test and all 40 verified trials.
const median = (times: number[]) => [...times].sort((a, b) => a - b)[2];
export const IDM_BENCH = [
  { capped: true, maximum: true, bodo: [4.1833, 2.35909, 2.54539, 2.91358, 4.53432], idm: [7.81495, 8.91406, 8.55099, 8.42847, 8.54467] },
  { capped: true, maximum: false, bodo: [16.07127, 16.05022, 16.06597, 16.05797, 16.19006], idm: [17.09796, 16.93666, 16.91705, 16.83483, 16.769] },
  { capped: false, maximum: true, bodo: [1.04059, 2.98543, 17.94517, 2.97538, 0.52707], idm: [0.93511, 0.68082, 0.50402, 0.65568, 0.70777] },
  { capped: false, maximum: false, bodo: [0.528, 0.24468, 0.42054, 0.33644, 0.22168], idm: [0.51701, 0.4318, 0.44753, 0.52885, 0.46784] },
].map(({ capped, maximum, bodo, idm }) => ({ capped, maximum, bodo: median(bodo), idm: median(idm) }));
