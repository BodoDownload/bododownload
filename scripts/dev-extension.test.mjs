import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';
import { prepare } from './dev-extension.mjs';

const source = new URL('../browser/chrome/', import.meta.url);
const popup = readFileSync(new URL('./dev-extension-popup.mjs', import.meta.url), 'utf8');
const api = 'https://api.github.com/repos/BodoDownload/bododownload/actions/';
const repo = 1494130157;
const run = {
  id: 732, run_number: 107, head_sha: 'a'.repeat(40), head_branch: 'development',
  status: 'completed', event: 'push', conclusion: 'success', path: '.github/workflows/package.yml',
  repository: { id: repo }, head_repository: { id: repo }
};
const artifact = {
  id: 812, name: 'bododownload-browser-extension', size_in_bytes: 5412, expired: false,
  digest: 'sha256:' + '0'.repeat(64),
  workflow_run: { id: run.id, repository_id: repo, head_repository_id: repo,
    head_branch: run.head_branch, head_sha: run.head_sha }
};

test('only the unpacked tester popup gains a separate local script', t => {
  const dir = mkdtempSync(join(tmpdir(), 'bodo-extension-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  cpSync(source, dir, { recursive: true });
  for (const invalid of ['0', '-1', '1.5', '1e3', '1"><script>', '9007199254740992']) {
    assert.throws(() => prepare(dir, invalid), /build number/);
  }
  assert.throws(() => prepare(source, '107'), /tester copy/);
  const manifest = join(dir, 'manifest.json');
  const original = readFileSync(manifest);
  const store = JSON.parse(original);
  delete store.key;
  writeFileSync(manifest, JSON.stringify(store));
  assert.throws(() => prepare(dir, '107'), /tester copy/);
  assert.equal(existsSync(join(dir, 'dev-update.mjs')), false);
  writeFileSync(manifest, original);
  execFileSync(process.execPath, ['scripts/dev-extension.mjs', dir, '107']);
  const html = readFileSync(join(dir, 'popup.html'), 'utf8');
  assert.match(html, /id="dev-update" data-build="107" hidden/);
  assert.match(html, /class="button primary" target="_blank" rel="noopener noreferrer"/);
  assert.match(html, /reload it in Extensions/);
  assert.match(html, /src="popup.js"[\s\S]*src="dev-update.mjs"/);
  assert.equal(readFileSync(join(dir, 'dev-update.mjs'), 'utf8'), popup);
  for (const file of ['manifest.json', 'worker.js', 'handoff.mjs', 'popup.js', 'popup.css']) {
    assert.deepEqual(readFileSync(join(dir, file)), readFileSync(new URL(file, source)));
  }
  assert.doesNotMatch(readFileSync(new URL('popup.html', source), 'utf8'), /dev-update/);
  assert.throws(() => prepare(dir, '108'), /Unexpected extension popup/);
});

function fixture({ runs = [run], artifacts = [artifact], respond } = {}) {
  let now = 1_000_000;
  const calls = [];
  const session = {};
  const storage = {
    get: async key => ({ [key]: session[key] }),
    set: async data => Object.assign(session, data)
  };
  async function open(current = 106) {
    const span = {};
    const a = {};
    const card = { hidden: true, dataset: { build: String(current) }, querySelector: s => ({ a, span })[s] };
    await runInNewContext(popup, {
      chrome: { storage: { session: storage } },
      document: { querySelector: s => s === '#dev-update' ? card : null },
      TextDecoder, AbortSignal, Date: { now: () => now },
      fetch: async (url, init) => {
        calls.push({ url, init });
        if (respond) return respond(url);
        const response = Response.json(url.endsWith('/artifacts') ? { artifacts } : { workflow_runs: runs });
        return Object.defineProperty(response, 'url', { value: url });
      }
    });
    return { hidden: card.hidden, label: span.textContent, link: a.href };
  }
  return { open, calls, session, advance: ms => { now += ms; } };
}

test('only the newest eligible build links to the fixed run page, with cached anonymous checks', async () => {
  const newerFork = { ...run, run_number: 109, head_repository: { id: 1 } };
  const f = fixture({ runs: [newerFork, { ...run, id: 2, run_number: 106 }, run] });
  const offer = await f.open(105);
  assert.deepEqual(offer, { hidden: false, label: 'Dev build 107 is available',
    link: 'https://github.com/BodoDownload/bododownload/actions/runs/732' });
  assert.deepEqual(await f.open(105), offer);
  assert.deepEqual(f.calls.map(c => c.url), [
    api + 'workflows/package.yml/runs?branch=development&event=push&status=success&per_page=5',
    api + 'runs/732/artifacts'
  ]);
  for (const { init } of f.calls) {
    assert.equal(init.mode, 'cors');
    assert.equal(init.credentials, 'omit');
    assert.equal(init.redirect, 'error');
    assert.equal(init.referrerPolicy, 'no-referrer');
    assert.equal(init.headers, undefined);
  }
  f.advance(30 * 60_000);
  await f.open(105);
  assert.equal(f.calls.length, 4);
  assert.equal((await f.open(107)).hidden, true);
  assert.equal((await f.open(107)).hidden, true);
  assert.equal(f.calls.length, 5);
});

test('wrong origin, workflow, branch, event or stale builds skip artifact lookup', async () => {
  for (const change of [
    { repository: { id: 1 } }, { head_repository: { id: 2 } }, { head_branch: 'main' },
    { path: '.github/workflows/release.yml' }, { event: 'pull_request' }, { conclusion: 'failure' },
    { status: 'queued' }, { head_sha: 'invalid' }, { id: '../other' }, { run_number: 106 },
    { run_number: 105 }, { run_number: '109' }
  ]) {
    const f = fixture({ runs: [{ ...run, ...change }] });
    assert.equal((await f.open()).hidden, true, JSON.stringify(change));
    assert.equal(f.calls.length, 1);
  }
});

test('rejects duplicate, expired, mismatched or unverified artifacts', async () => {
  const origin = changes => ({ workflow_run: { ...artifact.workflow_run, ...changes } });
  const invalid = [
    { id: 0 }, { name: 'bododownload-windows-x64' }, { expired: true }, { expired: undefined },
    { digest: undefined }, { digest: 'sha256:bad' }, { size_in_bytes: 0 }, { size_in_bytes: 128 * 1024 * 1024 + 1 },
    origin({ id: 1 }), origin({ repository_id: 2 }), origin({ head_repository_id: 3 }),
    origin({ head_branch: 'main' }), origin({ head_sha: 'b'.repeat(40) })
  ];
  for (const artifacts of [[], [artifact, artifact], ...invalid.map(change => [{ ...artifact, ...change }])]) {
    const f = fixture({ artifacts });
    assert.equal((await f.open()).hidden, true, JSON.stringify(artifacts));
    assert.equal(f.calls.length, 2);
  }
});

test('failed, redirected and oversized responses fail quietly and avoid repeated checks', async () => {
  for (const respond of [
    () => { throw new Error('offline'); }, () => new Response('', { status: 403 }),
    () => Response.json({ workflow_runs: [run] }),
    url => Object.defineProperty(new Response(' '.repeat(256 * 1024 + 1)), 'url', { value: url })
  ]) {
    const f = fixture({ respond });
    assert.equal((await f.open()).hidden, true);
    assert.equal((await f.open()).hidden, true);
    assert.equal(f.calls.length, 1);
  }
});
