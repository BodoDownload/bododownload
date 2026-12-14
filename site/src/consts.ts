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
const platforms = (import.meta.env.BODODOWNLOAD_PLATFORMS || 'all').split(',');
export const DOWNLOADS = [
  { os: 'windows', name: 'Windows', choice: 'the x64 installer for Windows 10 or 11', detail: '10 or 11 · x64 installer', file: 'BodoDownload-windows-x64-setup.exe' },
  { os: 'macos', name: 'macOS', choice: 'the disk image for a Mac with Apple silicon', detail: 'Apple silicon · disk image', file: 'BodoDownload-macos-arm64.dmg' },
  { os: 'linux', name: 'Linux', choice: 'the ARM64 .deb package for Debian or Ubuntu', detail: 'ARM64 · Debian / Ubuntu', file: 'BodoDownload-linux-arm64.deb' },
  { os: 'android', name: 'Android', choice: 'the ARM64 APK for Android', detail: 'ARM64 · APK', file: 'BodoDownload-android-arm64.apk' },
].map(item => ({ ...item, published: platforms.includes('all') || platforms.includes(item.os) }));
