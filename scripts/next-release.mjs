// The release workflow holds one publication queue while choosing, building and tagging.
// Tags are the version ledger. No bot commit is needed to bump the installed app version.
import { execFileSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';

const pattern = /^v(0|[1-9]\d{0,3})\.(0|[1-9]\d{0,2})\.(0|[1-9]\d{0,2})$/;
function code(tag) {
  const match = pattern.exec(tag);
  if (!match) throw new Error('Invalid release tag: ' + tag);
  return match.slice(1).reduce((n, part) => n * 1000 + Number(part), 0);
}

export function plan(tags, onHead, requested) {
  const versions = tags.filter(tag => pattern.test(tag));
  const latest = versions.sort((a, b) => code(b) - code(a))[0];
  if (!latest) throw new Error('No release tags found. Check that the full history was fetched.');
  const current = versions.find(tag => onHead.includes(tag));
  if (current && current !== latest) throw new Error('This commit was already superseded by ' + latest);
  const next = code(latest) + 1;
  // Match the Android versionCode scheme. Carry patch 999 into the next minor.
  const tag = requested || current ||
    ['v' + Math.floor(next / 1000000), Math.floor(next / 1000) % 1000, next % 1000].join('.');
  const value = code(tag);
  if (value < code(latest) || (tag === latest && !current)) throw new Error('Cannot publish over ' + latest);
  if (value > 2100000000) throw new Error('Version exceeds the Android versionCode limit');
  return { latest, tag };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const git = (...args) => execFileSync('git', args, {encoding: 'utf8'}).trim().split('\n');
  const { latest, tag } = plan(git('tag', '--list', 'v*'), git('tag', '--points-at', 'HEAD'), process.argv[2]);
  // An old, previously untagged run must never replace a newer release on retry.
  git('merge-base', '--is-ancestor', latest, 'HEAD');
  console.log(tag);
}
