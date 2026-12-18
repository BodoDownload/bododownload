import assert from 'node:assert/strict';
import { test } from 'node:test';
import { appleReviews } from './apple-review.mjs';
import { chromeReview } from './chrome-review.mjs';
import { app, edits, playReviews } from './play-upload.mjs';
import { checkReviews } from './store-review.mjs';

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
