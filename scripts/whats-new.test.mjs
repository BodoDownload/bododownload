import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { collect, fallback, latestPublished, notesSince, render } from './whats-new.mjs';

test('each store drops lines about other platforms', () => {
  const items = ['Pair phones and computers (#27)', 'Integrate a native Windows queue', 'Ship the Android widget',
    'Sign the iPhone build', 'Add a Mac menu bar item'];
  assert.equal(render('github', items), items.map(i => '- ' + i.replace(' (#27)', '')).join('\n'));
  assert.equal(render('ios', items), '• Pair phones and computers\n• Sign the iPhone build\n• Add a Mac menu bar item');
  assert.equal(render('play', items), '• Pair phones and computers\n• Ship the Android widget');
});

test('notes fit Play’s 500 characters and fall back when empty', () => {
  const long = Array.from({ length: 20 }, (_, i) => `Improvement number ${i} with a fairly long description`);
  const play = render('play', long);
  assert.ok(play.length <= 500 && play.split('\n').length > 5, play);
  assert.equal(render('play', []), fallback);
  assert.equal(render('ios', ['Windows only change']), fallback);
  assert.equal(render('github', ['Same', 'same', '- Same']), '- Same');
  assert.throws(() => render('chrome', []), /Unknown store/);
});

// A disposable repository whose commits each write their subject, or the given text, to a file.
function history(t) {
  const dir = mkdtempSync(join(tmpdir(), 'whats-new-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const git = (...args) => execFileSync('git', ['-C', dir, ...args], { encoding: 'utf8' }).trim();
  const commit = (path, subject, text = subject) => {
    mkdirSync(join(dir, path, '..'), { recursive: true });
    writeFileSync(join(dir, path), text);
    git('add', '-A');
    git('-c', 'user.name=t', '-c', 'user.email=t@example.com', '-c', 'commit.gpgsign=false', 'commit', '-qm', subject);
  };
  git('init', '-q');
  return { git, commit };
}

test('collects app commits since the previous stable tag, or curated lines', t => {
  const { git, commit } = history(t);
  commit('src/a.ts', 'First app change');
  git('tag', 'v0.1.9');
  commit('site/index.astro', 'Restyle the website');
  commit('crates/engine/lib.rs', 'Download faster over HTTP/2 (#40)');
  commit('.github/workflows/release.yml', 'Tune CI');
  assert.deepEqual(collect('v0.1.10', 'HEAD', git), { previous: 'v0.1.9', items: ['Download faster over HTTP/2 (#40)'] });
  assert.deepEqual(collect('v0.1.9', 'HEAD', git), { previous: undefined, items: [] });

  commit('store/whats-new.md', '# What\'s new\n\n- Pause and resume from the lock screen\n- Faster queue\n');
  assert.deepEqual(collect('v0.1.10', 'HEAD', git).items, ['- Pause and resume from the lock screen', '- Faster queue']);
  git('tag', 'v0.1.10');
  commit('src/b.ts', 'Show transfer speed in the tray');
  assert.deepEqual(collect('v0.1.11', 'HEAD', git), { previous: 'v0.1.10', items: ['Show transfer speed in the tray'] });

  // A later edit ships only the lines it adds.
  commit('store/whats-new.md', '# What\'s new\n\n- Pause and resume from the lock screen\n- Faster queue\n- Share links from any app\n');
  assert.deepEqual(collect('v0.1.11', 'HEAD', git).items, ['- Share links from any app']);
  git('tag', 'v0.1.11');
  commit('src/c.ts', 'Retry stalled parts sooner');
  // A store still on v0.1.9 hears about everything since then, newest release first.
  assert.deepEqual(collect('v0.1.12', 'HEAD', git, 'v0.1.9').items, ['Retry stalled parts sooner',
    '- Share links from any app', '- Pause and resume from the lock screen', '- Faster queue']);
  assert.equal(collect('v0.1.12', 'HEAD', git, 'v0.1.11').previous, 'v0.1.11');
  assert.equal(collect('v0.1.12', 'HEAD', git, 'v0.2.0').previous, 'v0.1.11');
});

test('a handwritten note replaces the subjects of its own release only', t => {
  const { git, commit } = history(t);
  commit('src/a.ts', 'First app change');
  git('tag', 'v0.1.5');
  commit('src/b.ts', 'Tidy the queue internals');
  commit('store/whats-new.md', 'Describe v0.1.6', '- Queue downloads from any app\n');
  git('tag', 'v0.1.6');
  commit('src/c.ts', 'Fix downloads that never resume');
  git('tag', 'v0.1.7');
  assert.equal(notesSince('play', 'v0.1.7', 'v0.1.5', 'v0.1.7', git),
    '• Fix downloads that never resume\n• Queue downloads from any app');
  // The end tag itself is not another release, and one release alone keeps only its own notes.
  assert.equal(notesSince('play', 'v0.1.7', 'v0.1.6', 'v0.1.7', git), '• Fix downloads that never resume');
  assert.equal(notesSince('play', 'v0.1.6', 'v0.1.5', 'v0.1.6', git), '• Queue downloads from any app');
  // Play's limit keeps the newest release.
  commit('src/d.ts', 'Newest '.padEnd(480, 'x'));
  assert.match(notesSince('play', 'v0.1.8', 'v0.1.5', 'HEAD', git), /^• Newest x+$/);
});

test('GitHub notes start from the latest published release, not from a tag nobody received', async t => {
  const { git, commit } = history(t);
  commit('src/a.ts', 'First app change');
  git('tag', 'v0.1.19');
  commit('src/b.ts', 'Resume after a restart');
  git('tag', 'v0.1.20'); // Its publication failed.
  commit('src/c.ts', 'Show the time left');
  const lookup = (body, status = 200) => latestPublished({ GH_TOKEN: 'fixture' }, async (url, options) => {
    assert.equal(url, 'https://api.github.com/repos/BodoDownload/bododownload/releases/latest');
    assert.equal(options.headers.Authorization, 'Bearer fixture');
    return Response.json(body, { status });
  });
  const release = { tag_name: 'v0.1.19', draft: false, prerelease: false };
  assert.deepEqual(collect('v0.1.21', 'HEAD', git, await lookup(release)),
    { previous: 'v0.1.19', items: ['Show the time left', 'Resume after a restart'] });
  assert.deepEqual(collect('v0.1.21', 'HEAD', git).items, ['Show the time left']);

  assert.equal(await lookup({}, 404), undefined);
  for (const status of [401, 403, 500]) await assert.rejects(lookup({}, status), new RegExp('HTTP ' + status));
  for (const change of [{ tag_name: 'nightly' }, { tag_name: undefined }, { draft: true }, { prerelease: true }]) {
    await assert.rejects(lookup({ ...release, ...change }), /Unexpected latest release/);
  }
  await assert.rejects(latestPublished({}, async () => { throw new Error('offline'); }), /offline/);
});

test('a failed release lookup stops the command without printing notes', () => {
  const cli = fetch => spawnSync(process.execPath, ['--import', 'data:text/javascript,' + encodeURIComponent('globalThis.fetch = ' + fetch),
    'scripts/whats-new.mjs', 'github', 'v0.0.1', 'HEAD', 'published'], { encoding: 'utf8' });
  const failed = cli('async () => new Response("", { status: 503 })');
  assert.equal(failed.status, 1);
  assert.equal(failed.stdout, '');
  assert.match(failed.stderr, /HTTP 503/);
  assert.equal(cli('async () => new Response("", { status: 404 })').status, 0);
});
