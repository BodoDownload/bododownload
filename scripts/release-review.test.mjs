import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { checkMain, retryHeld } from './release-review.mjs';

const sha = 'a'.repeat(40);
const repository = { full_name: 'BodoDownload/bododownload' };
const run = {
  id: 123, event: 'workflow_dispatch', status: 'completed', conclusion: 'success',
  head_sha: sha, head_branch: 'main', path: '.github/workflows/stores.yml',
  repository, head_repository: repository,
};
const jobs = ['Review Apple and Microsoft', 'Review chrome', 'Review play'].map(name => ({ name, conclusion: 'success' }));
const held = { ...run, path: '.github/workflows/release.yml', event: 'push', conclusion: 'failure' };
const blocked = { name: 'reviews', conclusion: 'failure', steps: [{ name: 'Check store reviews', conclusion: 'failure' }] };

function fixture({ states = [run], reports = jobs, head = sha, candidate = held } = {}) {
  const writes = [];
  async function api(path, body) {
    if (body) writes.push([path, body]);
    if (path === 'git/ref/heads/main') return { object: { sha: head } };
    if (path === 'actions/workflows/stores.yml/dispatches') return { workflow_run_id: run.id };
    if (path === 'actions/runs/123') return states.shift();
    if (path === 'actions/runs/123/jobs?per_page=100') {
      const list = typeof reports === 'function' ? reports() : reports;
      return { jobs: list, total_count: list?.length };
    }
    if (path === 'actions/workflows/release.yml/runs?event=push&branch=main&head_sha=' + sha + '&per_page=1') {
      return { workflow_runs: [candidate] };
    }
    if (path === 'actions/runs/123/rerun') return {};
    assert.fail('Unexpected endpoint ' + path);
  }
  return { writes, api };
}

test('dispatch only the status check, wait for the matching run and verify every required job', async () => {
  const { writes, api } = fixture({ states: [{ ...run, status: 'queued' }, run] });
  await checkMain(sha, false, api, async () => {});
  assert.deepEqual(writes, [['actions/workflows/stores.yml/dispatches', {
    ref: 'main', inputs: { only: 'status', force: false },
  }]]);
});

test('wait for a status run that has no jobs yet, then require all of them', async () => {
  for (const status of ['queued', 'pending', 'waiting', 'requested', 'in_progress']) {
    const early = { ...run, status, conclusion: null };
    let waits = 0;
    const wait = async ms => { assert.equal(ms, 10000); waits++; };
    const polls = [[], [], jobs];
    await checkMain(sha, false, fixture({ states: [early, early, run], reports: () => polls.shift() }).api, wait);
    assert.equal(waits, 2);
    // Finishing without jobs, or never finishing, still holds the release.
    await assert.rejects(checkMain(sha, false, fixture({ states: [early, run], reports: [] }).api, wait), /Production held/);
    await assert.rejects(checkMain(sha, false, fixture({ states: Array(40).fill(early), reports: [] }).api, wait), /timed out/);
  }
  await assert.rejects(checkMain(sha, false, fixture({ states: [{ ...run, status: 'unknown' }], reports: [] }).api), /Unexpected/);
  await assert.rejects(checkMain(sha, false, fixture({ states: [{ ...run, status: 'pending' }], reports: () => undefined }).api), /Missing/);
});

test('hold on an unrelated, failed or incomplete status run, even when the workflow is green', async () => {
  for (const change of [
    { head_sha: 'b'.repeat(40) }, { id: 444 }, { head_branch: 'development' }, { event: 'push' },
    { conclusion: 'failure' }, { status: 'unknown' }, { path: '.github/workflows/other.yml' }, { head_repository: {} },
  ]) await assert.rejects(checkMain(sha, false, fixture({ states: [{ ...run, ...change }] }).api));
  for (const reports of [[], jobs.slice(1), [...jobs, jobs[0]], jobs.map(j => ({ ...j, conclusion: 'skipped' }))]) {
    await assert.rejects(checkMain(sha, false, fixture({ reports }).api));
  }
  await assert.rejects(checkMain(sha, false, async () => { throw new Error('404'); }), /404/);
});

test('manual override still requires current main, and a push or schedule cannot use --force', async () => {
  const { api, writes } = fixture();
  await checkMain(sha, true, api);
  assert.deepEqual(writes, []);
  await assert.rejects(checkMain(sha, true, fixture({ head: 'b'.repeat(40) }).api), /Stale/);
  for (const event of ['push', 'schedule', 'pull_request']) {
    const result = spawnSync(process.execPath, ['scripts/release-review.mjs', 'check', '--force'], {
      encoding: 'utf8', env: { GITHUB_EVENT_NAME: event, GITHUB_REPOSITORY: repository.full_name, GITHUB_REF: 'refs/heads/main' },
    });
    assert.equal(result.status, 1);
    assert.match(result.stderr, /Invalid release review request/);
  }
});

test('the six-hour retry replays only the exact push held at either review check', async () => {
  for (const name of ['reviews', 'publish']) {
    const { api, writes } = fixture({ reports: [{ ...blocked, name }, { name: 'android', conclusion: 'skipped' }] });
    await retryHeld(sha, api);
    assert.deepEqual(writes, [['actions/runs/123/rerun', {}]]);
  }
});

test('never retry an unqueued, superseded, untrusted or otherwise broken release', async () => {
  for (const change of [
    { event: 'workflow_dispatch' }, { head_branch: 'development' }, { status: 'in_progress' },
    { head_sha: 'b'.repeat(40) }, { conclusion: 'success' }, { head_repository: {} },
  ]) {
    const { api, writes } = fixture({ candidate: { ...held, ...change }, reports: [blocked] });
    await assert.rejects(retryHeld(sha, api));
    assert.deepEqual(writes, []);
  }
  for (const reports of [[], [blocked, blocked], [{ ...blocked, name: 'windows' }],
    [{ ...blocked, name: 'publish', steps: [{ name: 'Sign', conclusion: 'failure' }] }]]) {
    const { api, writes } = fixture({ reports });
    await assert.rejects(retryHeld(sha, api));
    assert.deepEqual(writes, []);
  }
});

test('the command line dispatches only an explicit manual operation, with force off by default', () => {
  // Shadow gh in the child shell so tests can never dispatch a workflow.
  const cli = (...args) => spawnSync('/bin/bash', ['-c',
    'gh() { printf "%s " "$@"; }; source scripts/release.sh', 'test', ...args],
    { encoding: 'utf8', env: { PATH: '/dev/null' } });
  const normal = cli('release', 'v0.1.20');
  assert.equal(normal.status, 0, normal.stderr);
  assert.match(normal.stdout, /release.yml .*--ref main .*dry_run=false .*force=false/);
  assert.match(cli('stores', 'play', '--force').stdout, /stores.yml .*--ref main .*only=play .*force=true/);
  for (const args of [[], ['release', 'development'], ['stores', 'status', '--force'], ['stores', 'all', '--forced']]) {
    assert.equal(cli(...args).status, 2);
  }
});

test('a rehearsal that skips the review check still runs every build', () => {
  const workflow = readFileSync('.github/workflows/release.yml', 'utf8');
  const builds = [...workflow.matchAll(/^ {2}(\w+):\n {4}needs: version\n((?: {4}.*\n)+)/gm)];
  assert.deepEqual(builds.map(([, name]) => name), ['android', 'macos', 'windows', 'linux', 'extension']);
  for (const [, name, body] of builds) {
    assert.match(body, /^ {4}if: \$\{\{ !cancelled\(\) && needs\.version\.result == 'success'/m, name);
  }
});
