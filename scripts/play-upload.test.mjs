import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { Deferred, upload } from './play-upload.mjs';

const token = 'fixture-access-token';
const payload = Buffer.from('signed bundle fixture');
const bundle = { versionCode: 1002, sha256: createHash('sha256').update(payload).digest('hex') };
const server = 'https://androidpublisher.googleapis.com';
const app = '/androidpublisher/v3/applications/com.bododownload.client';
const edits = app + '/edits';
const edit = edits + '/123';
const track = edit + '/tracks/production';
const releases = app + '/tracks/production/releases';
const media = '/upload' + edit + '/bundles?uploadType=media';
const commit = edit + ':commit?changesInReviewBehavior=ERROR_IF_IN_REVIEW';

function release(state, versionCode = 1002) {
  return {
    track: 'production', releaseName: 'v0.1.2', activeArtifacts: [{ versionCode }],
    releaseLifecycleState: 'RELEASE_LIFECYCLE_STATE_' + state,
  };
}

function fixture(t, {
  bundles = [], states = [[], [release('IN_REVIEW')]], error, uploaded = bundle, beta = [], production = [],
  internal = [], productionResponse, internalStatus, active = [], committed, committedBundle = bundle, notes = '',
} = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'play-upload-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = join(dir, 'example.aab');
  writeFileSync(file, payload);
  const calls = [];
  const text = typeof notes === 'function' ? notes('v0.1.1') : notes;
  t.mock.method(globalThis, 'fetch', async (url, init) => {
    const req = new Request(url, init);
    assert.equal(req.redirect, 'error');
    assert.equal(req.headers.get('authorization'), 'Bearer ' + token);
    const path = req.url.slice(server.length);
    assert.equal(req.url, server + path);
    calls.push(req.method + ' ' + path);
    if (path === edits) return Response.json({ id: calls.includes('POST ' + commit) ? '456' : '123' });
    if (path === edits + '/456/tracks') return Response.json({ tracks: [{ track: internal[0], releases: committed }] });
    if (path === edits + '/456/bundles') return Response.json({ bundles: [committedBundle] });
    if (path === edits + '/456' && req.method === 'DELETE') return new Response(null, { status: 204 });
    if (path === edit + '/bundles') return Response.json({ bundles });
    if (path === edit + '/details' && text) return Response.json({ defaultLanguage: 'en-US', title: 'BodoDownload' });
    if (path === edit + '/apks') return Response.json({ apks: [{ versionCode: 1300 }] });
    if (path === edit + '/tracks') {
      return Response.json({ tracks: [{ track: 'production', releases: production }, { track: 'beta' }, ...internal.map(track => ({ track, releases: active }))] });
    }
    if (path === app + '/tracks/beta/releases') return Response.json({ releases: beta });
    if (path === releases) return productionResponse ?? Response.json({ releases: internal.length ? [] : states.shift() });
    if (internal.length && path === app + '/tracks/' + internal[0] + '/releases') {
      if (internalStatus) return Response.json({ error: {} }, { status: internalStatus });
      return Response.json({ releases: states.shift() });
    }
    if (path === media) {
      assert.deepEqual(Buffer.from(await req.arrayBuffer()), payload);
      return Response.json(uploaded);
    }
    if (path === edit + '/tracks/' + (internal[0] ?? 'production') && req.method === 'GET') {
      return Response.json({ releases: [{ name: 'v0.1.1', status: 'completed', versionCodes: ['1001'] }] });
    }
    if (path === edit + '/tracks/' + (internal[0] ?? 'production')) {
      const data = await req.json();
      const expected = { name: 'v0.1.2', versionCodes: ['1002'], status: 'completed' };
      if (text) expected.releaseNotes = [{ language: 'en-US', text: text.trim() }];
      assert.deepEqual(data, { track: internal[0] ?? 'production', releases: [expected] });
      return Response.json(data);
    }
    if (path === commit) {
      assert.equal(await req.text(), '');
      return error ? Response.json({ error }, { status: 400 }) : Response.json({ id: '123' });
    }
    if (path === edit && req.method === 'DELETE') return new Response(null, { status: 204 });
    assert.fail('unexpected Play request');
  });
  const run = (args = [file, 'v0.1.2', 'production'], accessToken = token) => upload(args, accessToken, async () => {}, notes);
  return { run, calls, file };
}

for (const id of ['qa', 'internal']) {
  test('targets only the internal track returned by Play (' + id + ')', async t => {
    const { run, calls, file } = fixture(t, { internal: [id], states: [[], [{ ...release('PUBLISHED'), track: id }]] });
    assert.match(await run([file, 'v0.1.2', 'internal']), /PUBLISHED/);
    assert.deepEqual(calls.filter(c => c.startsWith('PUT ')), ['PUT ' + edit + '/tracks/' + id]);
  });
}

const completed = code => [{ status: 'completed', versionCodes: [String(code)] }];
const denied = { internal: ['internal'], internalStatus: 403 };
test('a denied internal status read checks the committed track and bundle in a new edit', async t => {
  const { run, calls, file } = fixture(t, {
    ...denied, active: completed(1001), committed: completed(1002), productionResponse: new Response('', { status: 403 }),
  });
  assert.match(await run([file, 'v0.1.2', 'internal']), /active on the internal track .*review status unavailable/);
  assert.deepEqual(calls.slice(-6), ['POST ' + commit, 'GET ' + app + '/tracks/internal/releases',
    'POST ' + edits, 'GET ' + edits + '/456/tracks',
    'GET ' + edits + '/456/bundles', 'DELETE ' + edits + '/456']);
  assert.equal(calls.filter(c => c === 'POST ' + media).length, 1);
});

test('an existing internal build with a matching hash needs no new commit on status 403', async t => {
  const { run, calls, file } = fixture(t, { ...denied, active: completed(1002), bundles: [bundle] });
  assert.match(await run([file, 'v0.1.2', 'internal']), /already active on the internal track/);
  assert.ok(!calls.some(c => c.startsWith('PUT ') || c === 'POST ' + media || c === 'POST ' + commit));
});

for (const [why, options, expected] of [
  ['a newer release', { active: completed(1003) }, /newer build/],
  ['a draft', { active: [{ status: 'draft', versionCodes: ['1001'] }] }, /draft/],
  ['a different bundle', { active: completed(1002), bundles: [{ ...bundle, sha256: 'different' }] }, /SHA-256/],
  ['no bundle', { active: completed(1002) }, /SHA-256/],
  ['an occupied production track', { production: completed(1001), productionResponse: new Response('', { status: 403 }) }, /403/],
  ['an expired token', { internalStatus: 401 }, /401/],
]) {
  test('internal verification blocks ' + why, async t => {
    const { run, file, calls } = fixture(t, { ...denied, ...options });
    await assert.rejects(run([file, 'v0.1.2', 'internal']), expected);
    assert.ok(!calls.some(c => c.startsWith('PUT ') || c === 'POST ' + media || c === 'POST ' + commit));
  });
}

for (const options of [{ committed: completed(1001) }, { committed: completed(1002), committedBundle: { ...bundle, sha256: 'other' } }]) {
  test('the requested rollout is insufficient without a matching active track and SHA-256', async t => {
    const { run, file, calls } = fixture(t, { ...denied, ...options });
    await assert.rejects(run([file, 'v0.1.2', 'internal']), /does not match/);
    assert.equal(calls.at(-1), 'DELETE ' + edits + '/456');
    assert.equal(calls.filter(c => c === 'POST ' + commit).length, 1);
  });
}

test('denied production lifecycle reads still stop the release', async t => {
  const { run, calls } = fixture(t, { productionResponse: new Response('', { status: 403 }) });
  await assert.rejects(run(), /403/);
  assert.equal(calls.at(-1), 'DELETE ' + edit);
});

for (const body of ['', 'null', null]) {
  test('accepts an empty release list for unused production (' + JSON.stringify(body) + ')', async t => {
    const { run, file } = fixture(t, {
      internal: ['internal'], states: [[], [{ ...release('PUBLISHED'), track: 'internal' }]],
      productionResponse: new Response(body, { status: body === null ? 204 : 200 }),
    });
    assert.match(await run([file, 'v0.1.2', 'internal']), /PUBLISHED/);
  });
}

test('rejects invalid lifecycle replies and missing review data for an occupied track', async t => {
  const { run, calls, file } = fixture(t, {
    production: [{ status: 'completed', versionCodes: ['1001'] }],
    internal: ['internal'], productionResponse: new Response(''),
  });
  await assert.rejects(run([file, 'v0.1.2', 'internal']), /review status/);
  assert.ok(!calls.includes('POST ' + media));
});

test('malformed content on an unused track never authorizes another upload', async t => {
  const { run, calls, file } = fixture(t, { internal: ['internal'], productionResponse: new Response('invalid') });
  await assert.rejects(run([file, 'v0.1.2', 'internal']), /Invalid JSON/);
  assert.ok(!calls.includes('POST ' + media));
});

for (const internal of [[], ['qa', 'internal']]) {
  test('never substitutes production for an ambiguous or absent internal track ' + internal.length, async t => {
    const { run, calls, file } = fixture(t, { internal });
    await assert.rejects(run([file, 'v0.1.2', 'internal']), /one internal testing track/);
    assert.ok(!calls.includes('POST ' + media));
    assert.equal(calls.at(-1), 'DELETE ' + edit);
  });
}

test('submits the signed AAB, then waits for the right build in the Play lifecycle API', async t => {
  const previous = [release('PUBLISHED', 1001)];
  const { run, calls } = fixture(t, { states: [previous, previous, [release('IN_REVIEW')]] });
  assert.match(await run(), /production v0.1.2 .*IN_REVIEW/);
  assert.deepEqual(calls, [
    'POST ' + edits, 'GET ' + edit + '/bundles', 'GET ' + releases,
    'GET ' + edit + '/tracks', 'GET ' + app + '/tracks/beta/releases',
    'POST ' + media, 'PUT ' + track, 'POST ' + commit, 'GET ' + releases, 'GET ' + releases,
  ]);
});

for (const state of ['IN_REVIEW', 'APPROVED_NOT_PUBLISHED', 'PUBLISHED']) {
  test('a retry of the same ' + state + ' build only inspects Play', async t => {
    const { run, calls } = fixture(t, { bundles: [bundle], states: [[release(state)]] });
    assert.match(await run(), new RegExp('already ' + state));
    assert.deepEqual(calls, ['POST ' + edits, 'GET ' + edit + '/bundles', 'GET ' + releases, 'DELETE ' + edit]);
  });
}

test('reuses a matching bundle already in Play without a second media upload', async t => {
  const { run, calls } = fixture(t, { bundles: [bundle] });
  assert.match(await run(), /IN_REVIEW/);
  assert.ok(!calls.includes('POST ' + media));
  assert.ok(calls.includes('POST ' + commit));
});

test('does not accept a different AAB under the same code as a successful retry', async t => {
  const { run, calls } = fixture(t, {
    bundles: [{ ...bundle, sha256: 'other' }], states: [[release('IN_REVIEW')]],
  });
  await assert.rejects(run(), /SHA-256/);
  assert.equal(calls.at(-1), 'DELETE ' + edit);
  assert.ok(!calls.includes('POST ' + media));
});

test('an unexpected build number from Play aborts the edit', async t => {
  const { run, calls } = fixture(t, { uploaded: { ...bundle, versionCode: 1001 } });
  await assert.rejects(run(), /version code/);
  assert.ok(!calls.includes('PUT ' + track));
  assert.equal(calls.at(-1), 'DELETE ' + edit);
});

test('defers while a previous version is being reviewed', async t => {
  const { run, calls } = fixture(t, { states: [[release('IN_REVIEW', 1001)]] });
  await assert.rejects(run(), Deferred);
  assert.ok(!calls.includes('POST ' + media));
  assert.equal(calls.at(-1), 'DELETE ' + edit);
});

test('blocks unrelated pending Console releases on another track', async t => {
  const { run, calls } = fixture(t, { beta: [{ ...release('NOT_SENT_FOR_REVIEW', 1001), track: 'beta' }] });
  await assert.rejects(run(), /Resolve pending/);
  assert.ok(!calls.includes('POST ' + media));
});

test('a review starting during upload defers and discards the edit without cancelling', async t => {
  const { run, calls } = fixture(t, { error: { details: [{ reason: 'CHANGES_ALREADY_IN_REVIEW' }] } });
  await assert.rejects(run(), Deferred);
  assert.deepEqual(calls.slice(-2), ['POST ' + commit, 'DELETE ' + edit]);
});

test('manual review requirements fail without logging credentials or committing a draft', async t => {
  const error = { message: 'changesNotSentForReview ' + token };
  const { run, calls } = fixture(t, { error });
  await assert.rejects(run(), err => {
    assert.match(err.message, /manual review/);
    assert.ok(!err.message.includes(token));
    return true;
  });
  assert.deepEqual(calls.slice(-2), ['POST ' + commit, 'DELETE ' + edit]);
});

test('a successful commit without a submission fails', async t => {
  const { run } = fixture(t, { states: [[], [release('NOT_SENT_FOR_REVIEW')]] });
  await assert.rejects(run(), /Send for review/);
});

test('requires a confirmed release lifecycle even after a successful commit', async t => {
  const { run, calls } = fixture(t, { states: [[]] });
  await assert.rejects(run(), /review is unconfirmed/);
  assert.equal(calls.filter(c => c === 'POST ' + commit).length, 1);
});

test('a completed track alone cannot authorize replaying an unconfirmed commit', async t => {
  const production = [{ status: 'completed', versionCodes: ['1002'] }];
  const { run, calls } = fixture(t, { production, bundles: [bundle] });
  await assert.rejects(run(), /already has this or a newer build/);
  assert.ok(!calls.includes('PUT ' + track));
});

test('does not overwrite a staged rollout', async t => {
  const production = [{ status: 'inProgress', versionCodes: ['1001'] }];
  const { run, calls } = fixture(t, { production });
  await assert.rejects(run(), /draft or staged/);
  assert.ok(!calls.includes('POST ' + media));
});

test('an older retry cannot replace a newer release', async t => {
  const { run, calls } = fixture(t, { states: [[release('PUBLISHED', 1003)]] });
  await assert.rejects(run(), /newer build/);
  assert.ok(!calls.includes('POST ' + media));
});

test('max-code compares APKs and bundles and discards the edit', async t => {
  const { run, calls } = fixture(t, { bundles: [bundle] });
  assert.equal(await run(['--max-code']), 1300);
  assert.equal(calls.at(-1), 'DELETE ' + edit);
});

test('malformed credentials are never printed or sent', async t => {
  const { run, calls } = fixture(t);
  await assert.rejects(run(undefined, ''), /Play access token/);
  await assert.rejects(run(undefined, 'invalid token'), /Play access token/);
  assert.deepEqual(calls, []);
});

test('sends What’s new in the listing’s default language', async t => {
  const { run, calls } = fixture(t, { notes: '• Download faster over HTTP/2\n' });
  assert.match(await run(), /IN_REVIEW/);
  assert.ok(calls.includes('GET ' + edit + '/details'));
});

test('rejects notes over Play’s limit before committing', async t => {
  const { run, calls } = fixture(t, { notes: 'x'.repeat(501) });
  await assert.rejects(run(), /exceed 500/);
  assert.ok(!calls.includes('POST ' + commit) && calls.includes('DELETE ' + edit));
});

test('release notes cover everything since the release the track shows', async t => {
  const asked = [];
  const notes = shown => { asked.push(shown); return '• Since ' + shown; };
  const previous = [release('PUBLISHED', 1001)];
  const { run, calls } = fixture(t, { states: [previous, previous, [release('IN_REVIEW')]], notes });
  assert.match(await run(), /IN_REVIEW/);
  assert.deepEqual(asked, ['v0.1.1', 'v0.1.1']);
  assert.ok(calls.includes('GET ' + track));
});
