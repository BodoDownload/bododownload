import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { minimumVersion, plan } from './next-release.mjs';

test('advance the highest stable tag numerically, ignoring unrelated tags', () => {
  assert.equal(plan(['v0.1.1', 'v0.1.0'], []).tag, 'v0.1.2');
  assert.equal(plan(['v0.1.10', 'v0.1.9', 'other', 'v1.0.0-rc.1'], []).tag, 'v0.1.11');
  assert.equal(plan(['v0.1.999'], []).tag, 'v0.2.0');
  assert.equal(plan(['v0.999.999'], []).tag, 'v1.0.0');
});

test('a retry uses its existing tag, and an older run cannot supersede it', () => {
  const versions = ['v0.1.1', 'v0.1.2'];
  assert.equal(plan(versions, ['v0.1.2']).tag, 'v0.1.2');
  assert.throws(() => plan(versions, ['v0.1.1']), /superseded/);
  assert.throws(() => plan(versions, [], 'v0.1.2'), /publish over/);
  assert.throws(() => plan(versions, [], 'v0.1.1'), /publish over/);
  assert.equal(plan(versions, [], 'v0.2.0').tag, 'v0.2.0');
});

test('missing history, malformed requests and Android overflow stop publication', () => {
  assert.throws(() => plan([], []), /No release tags/);
  assert.throws(() => plan(['v0.1.0'], [], 'v1.00.3'), /Invalid release tag/);
  assert.throws(() => plan(['v2100.0.0'], []), /versionCode/);
});

test('a push keeps the committed minimum version and a manual run can only raise it', () => {
  // A push passes no request.
  assert.equal(minimumVersion('0.2.0\n', '', '0.2.1'), '0.2.0');
  assert.equal(minimumVersion('0.2.0\n', undefined, '0.2.0'), '0.2.0');
  assert.equal(minimumVersion('0.2.0\n', '0.0.0', '0.2.1'), '0.2.0');
  assert.equal(minimumVersion('0.2.0\n', '0.2.1', '0.3.0'), '0.2.1');
  assert.equal(minimumVersion('0.9.0', '0.10.0', '0.10.0'), '0.10.0');
  assert.equal(minimumVersion('0.0.0\n', '', '0.1.20'), '0.0.0');
  // A pull request's placeholder version cannot be compared with the floor.
  assert.equal(minimumVersion('0.2.0\n', ''), '0.2.0');
});

test('a missing, malformed or too high minimum version stops the release', () => {
  for (const committed of [undefined, '', '\n', 'v0.2.0', '0.2', '0.2.0\n0.3.0', '0.02.0']) {
    assert.throws(() => minimumVersion(committed, '0.1.0', '0.2.1'), /store\/minimum-version must be X.Y.Z/);
  }
  assert.throws(() => minimumVersion('0.0.0', 'latest', '0.2.1'), /requested minimum version must be/);
  assert.throws(() => minimumVersion('0.3.0', '', '0.2.1'), /cannot exceed/);
  assert.throws(() => minimumVersion('0.0.0', '0.3.0', '0.2.1'), /cannot exceed/);
});

test('the command resolves the committed file for the workflow', () => {
  const cli = (...args) => spawnSync(process.execPath, ['scripts/next-release.mjs', '--minimum-version', ...args], { encoding: 'utf8' });
  const committed = readFileSync('store/minimum-version', 'utf8').trim();
  assert.equal(cli('', '2000.0.0').stdout, committed + '\n');
  assert.equal(cli('1999.0.0', '2000.0.0').stdout, '1999.0.0\n');
  const failed = cli('2000.0.1', '2000.0.0');
  assert.equal(failed.status, 1);
  assert.equal(failed.stdout, '');
});
