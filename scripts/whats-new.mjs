// Write a release's "What's new" for GitHub and each store from the commits it adds.
//
//   node scripts/whats-new.mjs <github|play|ios|macos> <vX.Y.Z> [end-ref] [since-tag]
//
// The notes cover since-tag (the version a store shows now) or else the previous stable tag, up to
// end-ref, which defaults to the tag (or HEAD before the tag exists). If store/whats-new.md gains
// bullet lines in that range, the added lines are the notes. Otherwise each commit that touches the app contributes its subject line, so
// write subjects as something a user would understand.
import { execFileSync } from 'node:child_process';

export const appPaths = ['crates', 'src', 'src-tauri', 'browser', 'Cargo.toml', 'Cargo.lock'];
export const curatedFile = 'store/whats-new.md';
export const fallback = 'Performance and reliability improvements.';

// Store guidelines reject notes about other platforms (App Store guideline 2.3.10).
const mentions = {
  android: /\b(Android|Google Play)\b/i,
  apple: /\b(iOS|iPadOS|iPhone|iPad|macOS|App Store)\b|\bMac\b/,
  windows: /\bWindows\b/i,
  linux: /\b(Linux|Debian|Ubuntu)\b/i,
};
export const stores = {
  github: { limit: Infinity, bullet: '- ', omit: [] },
  play: { limit: 500, bullet: '• ', omit: ['apple', 'windows', 'linux'] },
  ios: { limit: 4000, bullet: '• ', omit: ['android', 'windows', 'linux'] },
  macos: { limit: 4000, bullet: '• ', omit: ['android', 'windows', 'linux'] },
};

const stable = /^v(\d+)\.(\d+)\.(\d+)$/;

function parse(tag) {
  const match = stable.exec(tag);
  if (!match) throw new Error(`Expected a vX.Y.Z tag, not ${tag}`);
  return match.slice(1).map(Number);
}

function older(a, b) {
  for (let i = 0; i < 3; i++) if (a[i] !== b[i]) return a[i] < b[i];
  return false;
}

// Turn subjects or curated lines into the notes one store accepts.
export function render(store, items) {
  const { limit, bullet, omit } = stores[store] ?? {};
  if (!bullet) throw new Error(`Unknown store: ${store}`);
  const seen = new Set();
  const lines = [];
  let length = 0;
  for (const raw of items) {
    const text = raw.replace(/^\s*[-*•]\s+/, '').replace(/\s*\(#\d+\)\s*$/, '').trim();
    if (!text || seen.has(text.toLowerCase()) || omit.some(os => mentions[os].test(text))) continue;
    seen.add(text.toLowerCase());
    const line = bullet + text;
    if (length + line.length + (lines.length ? 1 : 0) > limit) continue;
    length += line.length + (lines.length ? 1 : 0);
    lines.push(line);
  }
  return lines.length ? lines.join('\n') : fallback;
}

// `since` is the version a store shows now, when the caller knows it. Stores skip the releases in
// between, so their notes cover everything since then. Curated lines count only where the range
// adds them, so a line left in the file never ships twice.
export function collect(tag, end, git, since) {
  const current = parse(tag);
  const previous = since && stable.test(since) && older(parse(since), current) ? since
    : git('tag', '--list', 'v*', '--merged', end).split('\n')
      .filter(t => stable.test(t) && older(parse(t), current))
      .sort((a, b) => (older(parse(a), parse(b)) ? 1 : -1))[0];
  if (!previous) return { previous, items: [] };
  const range = previous + '..' + end;
  const added = git('diff', '--unified=0', range, '--', curatedFile).split('\n')
    .filter(line => /^\+\s*[-*•]\s+\S/.test(line)).map(line => line.slice(1));
  if (added.length) return { previous, items: added, curated: true };
  const subjects = git('log', '--no-merges', '--format=%s', range, '--', ...appPaths).split('\n');
  return { previous, items: subjects.filter(s => s && !/^(Revert|Merge)\b/.test(s)) };
}

const run = (...args) => execFileSync('git', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim();

// One store's notes for `tag`, from the version that store shows now.
export function notesSince(store, tag, since, end = tag, git = run) {
  return render(store, collect(tag, end, git, since).items);
}

if (import.meta.main) {
  const [store, tag, endArg, since] = process.argv.slice(2);
  const git = run;
  let end = endArg;
  if (!end) {
    try { git('rev-parse', '--verify', '--quiet', 'refs/tags/' + tag); end = tag; } catch { end = 'HEAD'; }
  }
  const { previous, items } = collect(tag, end, git, since);
  let notes = render(store, items);
  if (store === 'github' && previous) {
    const repo = process.env.GITHUB_REPOSITORY || 'BodoDownload/bododownload';
    notes += `\n\n**Full changelog:** https://github.com/${repo}/compare/${previous}...${tag}`;
  }
  process.stdout.write(notes + '\n');
}
