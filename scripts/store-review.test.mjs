import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { appleReviews } from './apple-review.mjs';
import { chromeReview } from './chrome-review.mjs';
import { app, edits, playReviews } from './play-upload.mjs';
import { checkReviews, verdict } from './store-review.mjs';

test('one pending Apple platform blocks, including alongside a live version', async () => {
  for (const state of ['IN_REVIEW', 'WAITING_FOR_REVIEW', 'ACCEPTED', 'REJECTED', 'PENDING_DEVELOPER_RELEASE',
    'PREPARE_FOR_SUBMISSION', 'WAITING_FOR_EXPORT_COMPLIANCE', 'UNKNOWN', 'REPLACED_WITH_NEW_VERSION']) {
    const result = await appleReviews(async (method, path, params) => {
      assert.equal(method, 'GET');
      if (path === 'apps/6847893656') return { data: { id: '6847893656', attributes: { bundleId: 'com.bododownload.client' } } };
      if (path.endsWith('/reviewSubmissions')) return { data: [] };
      assert.equal(path, 'apps/6847893656/appStoreVersions');
      const platform = params['filter[platform]'];
      const states = ['READY_FOR_DISTRIBUTION'];
      if (platform === 'IOS') states.push(state);
      return { data: states.map(appVersionState => ({ attributes: { platform, appVersionState } })) };
    });
    assert.deepEqual(result.map(r => r.clear), [state === 'REPLACED_WITH_NEW_VERSION', true]);
  }
});

test('Apple can have open review items even with both app versions live', async () => {
  const result = await appleReviews(async (method, path, params) => {
    assert.equal(method, 'GET');
    if (!params) return { data: { id: '6847893656', attributes: { bundleId: 'com.bododownload.client' } } };
    const platform = params['filter[platform]'];
    if (path.endsWith('/reviewSubmissions')) {
      assert.match(params['filter[state]'], /IN_REVIEW/);
      return { data: platform === 'IOS' ? [] : [{ attributes: { platform, state: 'IN_REVIEW' } }] };
    }
    return { data: [{ attributes: { platform, appVersionState: 'READY_FOR_DISTRIBUTION' } }] };
  });
  assert.deepEqual(result.map(r => r.clear), [true, false]);
});

test('check every Play track and discard the scratch edit even on denied access', async () => {
  for (const state of ['IN_REVIEW', 'APPROVED_NOT_PUBLISHED', 'NOT_APPROVED', 'PUBLISHED', 'UNKNOWN', 'denied']) {
    const calls = [];
    const play = async (method, path) => {
      calls.push(method + ' ' + path);
      if (path === edits) return { id: '123' };
      if (path === edits + '/123/tracks') return { tracks: ['production', 'internal', 'custom'].map(track => ({ track })) };
      if (path === app + '/tracks/custom/releases') {
        if (state === 'denied') throw new Error('403');
        return { releases: [{ track: 'custom', releaseLifecycleState: 'RELEASE_LIFECYCLE_STATE_' + state }] };
      }
      return { releases: [] };
    };
    if (state === 'denied') await assert.rejects(playReviews(play), /403/);
    else assert.equal((await playReviews(play))[0].clear, state === 'PUBLISHED');
    assert.deepEqual(calls, ['POST ' + edits, 'GET ' + edits + '/123/tracks',
      ...['production', 'internal', 'custom'].map(t => 'GET ' + app + '/tracks/' + t + '/releases'), 'DELETE ' + edits + '/123']);
  }
});

test('Chrome checks the published item and outstanding submission without an upload', async t => {
  const status = { itemId: 'kkeibjlcjfamjfmbkabdkfihmlebfkjc',
    publishedItemRevisionStatus: { state: 'PUBLISHED', distributionChannels: [{ crxVersion: '0.1.18' }] } };
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(options.method, 'GET');
    assert.match(url, /:fetchStatus$/);
    return Response.json(status);
  });
  assert.equal((await chromeReview('test')).clear, true);
  status.submittedItemRevisionStatus = { state: 'PENDING_REVIEW' };
  assert.equal((await chromeReview('test')).clear, false);
  status.warned = true;
  await assert.rejects(chromeReview('test'));
});

test('missing mandatory access or incomplete Partner Center settings cannot clear the hold', async () => {
  for (const name of ['apple', 'chrome', 'play', 'unknown']) await assert.rejects(checkReviews(name, {}));
  await assert.rejects(checkReviews('microsoft', { MICROSOFT_STORE_CLIENT_ID: 'partial' }));
  assert.match((await checkReviews('microsoft', {}))[0].state, /excluded/);
});

// Apple with v0.1.19 live on both platforms and what an interrupted v0.1.20 run left on iOS.
function interrupted({ version = {}, build = '1.10.20', others = [], reviews = [], items = [] } = {}) {
  const ios = [
    { id: 'live', attributes: { platform: 'IOS', versionString: '0.1.19', appVersionState: 'READY_FOR_DISTRIBUTION' } },
    { id: 'draft', attributes: { platform: 'IOS', versionString: '0.1.20', appVersionState: 'PREPARE_FOR_SUBMISSION', ...version },
      relationships: { build: { data: build && { type: 'builds', id: 'build' } } } },
    ...others.map(appVersionState => ({ id: 'other', attributes: { platform: 'IOS', versionString: '0.1.18', appVersionState } })),
  ];
  const mac = [{ id: 'mac', attributes: { platform: 'MAC_OS', versionString: '0.1.20', appVersionState: 'READY_FOR_DISTRIBUTION' } }];
  return async (method, path, params) => {
    assert.equal(method, 'GET');
    const isIos = params?.['filter[platform]'] === 'IOS';
    switch (path) {
      case 'apps/6847893656': return { data: { id: '6847893656', attributes: { bundleId: 'com.bododownload.client' } } };
      case 'apps/6847893656/appStoreVersions': return { data: isIos ? ios : mac,
        included: params.include === 'build' && isIos ? [{ type: 'builds', id: 'build', attributes: { version: build } }] : undefined };
      case 'apps/6847893656/reviewSubmissions': return {
        data: isIos ? reviews.map(state => ({ id: 'review', attributes: { platform: 'IOS', state } })) : [] };
      case 'reviewSubmissions/review/items': return {
        data: items.map(id => ({ relationships: { appStoreVersion: { data: id && { id } } } })) };
      default: return assert.fail('Unexpected request ' + path);
    }
  };
}
const latest = async () => 'v0.1.20';
const scheduled = api => checkReviews('apple', {}, true, { api: () => api, latest });

test('a scheduled run may finish only the draft an interrupted release left', async () => {
  for (const left of [
    {}, { reviews: ['READY_FOR_REVIEW'] },
    { version: { appVersionState: 'READY_FOR_REVIEW' }, reviews: ['READY_FOR_REVIEW'], items: ['draft'] },
    { others: ['REPLACED_WITH_NEW_VERSION'] },
  ]) {
    const checks = await scheduled(interrupted(left));
    assert.deepEqual(checks.map(c => [c.clear, c.resume]), [[false, 'ios'], [true, undefined]]);
    const { held, resume, lines } = verdict(checks);
    assert.deepEqual([held, resume], [false, ['ios']]);
    assert.match(lines[0], /^Resume · IOS — /);
    // The status check that releases rely on still holds for the same draft.
    const strict = verdict(await checkReviews('apple', {}, false, { api: () => interrupted(left), latest: assert.fail }));
    assert.deepEqual([strict.held, strict.resume], [true, []]);
  }
});

test('any other draft, build, submission or review still holds a scheduled run', async () => {
  for (const left of [
    { version: { versionString: '0.1.21' } }, { build: '1.10.21' }, { build: null },
    ...['WAITING_FOR_REVIEW', 'IN_REVIEW', 'REJECTED', 'METADATA_REJECTED', 'PENDING_DEVELOPER_RELEASE', 'UNKNOWN']
      .map(appVersionState => ({ version: { appVersionState } })),
    { others: ['PREPARE_FOR_SUBMISSION'] }, { others: ['READY_FOR_DISTRIBUTION'] },
    { reviews: ['IN_REVIEW'] }, { reviews: ['UNRESOLVED_ISSUES'], items: ['draft'] },
    { reviews: ['READY_FOR_REVIEW', 'READY_FOR_REVIEW'] },
    { reviews: ['READY_FOR_REVIEW'], items: ['other'] }, { reviews: ['READY_FOR_REVIEW'], items: [null] },
    { reviews: ['READY_FOR_REVIEW'], items: ['draft', 'event'] },
  ]) {
    const { held, resume } = verdict(await scheduled(interrupted(left)));
    assert.deepEqual([held, resume], [true, []], JSON.stringify(left));
  }
  // Without a published release there is nothing to match, and a failed lookup holds.
  const api = () => interrupted();
  assert.equal(verdict(await checkReviews('apple', {}, true, { api, latest: async () => undefined })).held, true);
  await assert.rejects(checkReviews('apple', {}, true, { api, latest: async () => { throw new Error('HTTP 503'); } }), /503/);
  for (const store of ['microsoft', 'chrome', 'play']) await assert.rejects(checkReviews(store, {}, true), /Only Apple/);
  assert.equal(verdict([]).held, true);
});

test('only the scheduled Stores run asks to resume a draft', () => {
  const uses = readFileSync('.github/workflows/stores.yml', 'utf8').split('\n').filter(line => line.includes('--resume-draft'));
  assert.deepEqual(uses.map(line => line.trim()),
    ["run: node scripts/store-review.mjs apple ${{ github.event_name == 'schedule' && '--resume-draft' || '' }}"]);
  assert.ok(!readFileSync('.github/workflows/release.yml', 'utf8').includes('--resume-draft'));
});
