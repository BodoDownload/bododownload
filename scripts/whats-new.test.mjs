import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { collect, fallback, render } from './whats-new.mjs';

test('each store drops lines about other platforms', () => {
  const items = ['Pair phones and computers (#27)', 'Reopen downloads from the Windows tray', 'Ship the Android widget',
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

test('collects app commits since the previous stable tag, or curated lines', t => {
  const dir = mkdtempSync(join(tmpdir(), 'whats-new-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const git = (...args) => execFileSync('git', ['-C', dir, ...args], { encoding: 'utf8' }).trim();
  const commit = (path, subject) => {
    mkdirSync(join(dir, path, '..'), { recursive: true });
    writeFileSync(join(dir, path), subject);
    git('add', '-A');
    git('-c', 'user.name=t', '-c', 'user.email=t@example.com', '-c', 'commit.gpgsign=false', 'commit', '-qm', subject);
  };
  git('init', '-q');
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
  // A store still on v0.1.9 hears about everything since then.
  assert.deepEqual(collect('v0.1.12', 'HEAD', git, 'v0.1.9').items,
    ['- Pause and resume from the lock screen', '- Faster queue', '- Share links from any app']);
  assert.equal(collect('v0.1.12', 'HEAD', git, 'v0.1.11').previous, 'v0.1.11');
  assert.equal(collect('v0.1.12', 'HEAD', git, 'v0.2.0').previous, 'v0.1.11');
});
