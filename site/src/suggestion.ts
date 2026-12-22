/** The installer to suggest for a browser. Null keeps the general download button. */
export function suggestedDownload(ua: string, touchPoints: number): { os: string; arch: string; label: string } | null {
  if (/Android/i.test(ua)) return { os: 'android', arch: 'arm64', label: 'Android' };
  if (/Windows/i.test(ua)) return { os: 'windows', arch: 'x64', label: 'Windows' };
  // Browsers report Intel on both Intel and Apple silicon Macs.
  if (/Macintosh/i.test(ua) && touchPoints < 2) return { os: 'macos', arch: 'arm64', label: 'Apple silicon' };
  // Some browsers report x86_64 on ARM64 too, so the label names the architecture.
  if (/Linux.*(aarch64|arm64)/i.test(ua)) return { os: 'linux', arch: 'arm64', label: 'Linux ARM64' };
  // A tablet that asks for desktop sites reports this too.
  if (/Linux.*(x86_64|amd64)/i.test(ua) && touchPoints < 2) return { os: 'linux', arch: 'x64', label: 'Linux x64' };
  return null;
}
