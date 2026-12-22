// Write a release's "What's new" for GitHub and each store from the commits it adds.
//
//   node scripts/whats-new.mjs <github|play|ios|macos> <vX.Y.Z> [end-ref] [since-tag|published]
//
// The notes cover since-tag (the version a store shows now) or else the previous stable tag, up to
// end-ref, which defaults to the tag (or HEAD before the tag exists). `published` asks GitHub for
// the latest published release, since a release that failed halfway can leave a tag nobody received.
// Each release in the range adds its own notes, newest first. If store/whats-new.md gains bullet
// lines in a release, those lines are its notes. Otherwise each commit that touches the app
// contributes its subject line, so write subjects as something a user would understand.
import { execFileSync } from 'node:child_process';

export const appPaths = ['crates', 'src', 'src-tauri', 'browser', 'Cargo.toml', 'Cargo.lock'];
export const curatedFile = 'store/whats-new.md';
const repository = 'BodoDownload/bododownload';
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

// One release's notes. Curated lines count only in the release that adds them, so a line left in
// the file never ships twice.
function changes(range, git) {
  const added = git('diff', '--unified=0', range, '--', curatedFile).split('\n')
    .filter(line => /^\+\s*[-*•]\s+\S/.test(line)).map(line => line.slice(1));
  if (added.length) return added;
  const subjects = git('log', '--no-merges', '--format=%s', range, '--', ...appPaths).split('\n');
  return subjects.filter(s => s && !/^(Revert|Merge)\b/.test(s));
}

// `since` is the version a store shows now, when the caller knows it. Stores skip the releases in
// between, so their notes cover everything since then, one release at a time. That way curated
// lines replace the subjects of their own release only.
export function collect(tag, end, git, since) {
  const current = parse(tag);
  const releases = git('tag', '--list', 'v*', '--merged', end).split('\n')
    .filter(t => stable.test(t) && older(parse(t), current))
    .sort((a, b) => (older(parse(a), parse(b)) ? 1 : -1));
  const previous = since && stable.test(since) && older(parse(since), current) ? since : releases[0];
  if (!previous) return { previous, items: [] };
  const points = [end, ...releases.filter(t => older(parse(previous), parse(t))), previous];
  return { previous, items: points.slice(1).flatMap((from, i) => changes(from + '..' + points[i], git)) };
}

// The release users have now. Only a 404 means nothing is published yet. Guessing after any
// other failure could leave changes out of the notes.
export async function latestPublished(env = process.env, request = fetch) {
  const url = `https://api.github.com/repos/${env.GITHUB_REPOSITORY || repository}/releases/latest`;
  const response = await request(url, {
    headers: env.GH_TOKEN ? { Authorization: 'Bearer ' + env.GH_TOKEN } : {},
    redirect: 'error', signal: AbortSignal.timeout(15000),
  });
  if (response.status === 404) return;
  if (!response.ok) throw new Error(`Cannot look up the latest release (HTTP ${response.status})`);
  const { tag_name: tag, draft, prerelease } = await response.json();
  if (draft !== false || prerelease !== false || !stable.test(tag)) throw new Error('Unexpected latest release');
  return tag;
}

const run = (...args) => execFileSync('git', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim();

// One store's notes for `tag`, from the version that store shows now.
export function notesSince(store, tag, since, end = tag, git = run) {
  return render(store, collect(tag, end, git, since).items);
}

if (import.meta.main) {
  const [store, tag, endArg, sinceArg] = process.argv.slice(2);
  const since = sinceArg === 'published' ? await latestPublished() : sinceArg;
  const git = run;
  let end = endArg;
  if (!end) {
    try { git('rev-parse', '--verify', '--quiet', 'refs/tags/' + tag); end = tag; } catch { end = 'HEAD'; }
  }
  const { previous, items } = collect(tag, end, git, since);
  let notes = render(store, items);
  if (store === 'github' && previous) {
    const repo = process.env.GITHUB_REPOSITORY || repository;
    notes += `\n\n**Full changelog:** https://github.com/${repo}/compare/${previous}...${tag}`;
  }
  process.stdout.write(notes + '\n');
}
