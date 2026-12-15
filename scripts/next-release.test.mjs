import { test } from 'node:test';
import assert from 'node:assert/strict';
import { plan } from './next-release.mjs';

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
