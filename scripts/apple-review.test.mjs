import assert from 'node:assert/strict';
import { generateKeyPairSync, verify } from 'node:crypto';
import { test } from 'node:test';
import { buildNumber, connect, runReview, Unavailable } from './apple-review.mjs';

const app = '6847893656';
const version = '0.1.2';
const number = '1.10.2';
const linked = { data: { type: 'builds', id: 'build' } };
const item = { relationships: { appStoreVersion: { data: { id: 'target' } } } };

function fixture(platform = 'ios') {
  const os = platform === 'ios' ? 'IOS' : 'MAC_OS';
  const released = { id: 'old', attributes: { versionString: '0.1.1', platform: os, appVersionState: 'READY_FOR_DISTRIBUTION' } };
  const target = { id: 'target', attributes: { platform: os, versionString: version, appVersionState: 'PREPARE_FOR_SUBMISSION' },
    relationships: { build: linked } };
  const draft = { id: 'draft', attributes: { platform: os, state: 'READY_FOR_REVIEW' } };
  const build = { id: 'build', attributes: { version: number, processingState: 'VALID', expired: false },
    relationships: { preReleaseVersion: { data: { id: 'release' } } } };
  const upload = { attributes: { platform: os, cfBundleShortVersionString: version, cfBundleVersion: number,
    state: { state: 'PROCESSING' } } };
  const replies = {
    ['GET apps/' + app]: { data: { id: app, attributes: { bundleId: 'com.bododownload.client' } } },
    'GET builds': { data: [build], included: [{ id: 'release', attributes: { platform: os, version } }] },
    ['GET apps/' + app + '/buildUploads']: { data: [] },
    ['GET apps/' + app + '/appStoreVersions']: { data: [released] },
    ['GET apps/' + app + '/reviewSubmissions']: { data: [] },
    'GET appStoreVersions/target/appStoreVersionLocalizations': { data: [
      { id: 'en', attributes: { whatsNew: '' } }, { id: 'fr', attributes: { whatsNew: 'Existing text' } },
    ] },
    'GET appStoreVersions/target/relationships/build': linked,
    'GET reviewSubmissions/draft/items': { data: [] },
    'POST appStoreVersions': { data: target },
    'POST reviewSubmissions': { data: draft },
    'PATCH reviewSubmissions/draft': { data: { id: 'draft', attributes: { state: 'WAITING_FOR_REVIEW' } } },
  };
  const writes = {};
  const api = async (method, path, body) => {
    const key = method + ' ' + path;
    if (key === 'GET builds') assert.deepEqual(body, {
      'filter[app]': app, 'filter[preReleaseVersion.platform]': os,
      'filter[preReleaseVersion.version]': version, 'filter[version]': number, include: 'preReleaseVersion',
    });
    if (method === 'GET') {
      const reply = replies[key];
      assert.ok(reply, 'Unexpected request ' + key);
      return reply;
    }
    assert.equal(writes[key], undefined, 'Duplicate write ' + key);
    writes[key] = body;
    if (key === 'POST reviewSubmissionItems') replies['GET reviewSubmissions/draft/items'].data = [item];
    return replies[key] ?? { data: body };
  };
  const run = options => runReview({ api, platform, version, mode: 'release',
    env: { APPLE_USES_NON_EXEMPT_ENCRYPTION: 'false', APPLE_WHATS_NEW: 'Approved release notes' },
    deliver: assert.fail, pause: assert.fail, notesFor: () => '', ...options });
  return { run, replies, writes, target, released, draft, build, upload };
}

test('release build numbers increase across patch and minor rollovers', () => {
  assert.equal(buildNumber(version), number);
  assert.equal(buildNumber('0.9.999'), '1.99.99');
  assert.equal(buildNumber('0.10.0'), '2.0.0');
  assert.throws(() => buildNumber('0.1.2-beta'));
  assert.throws(() => buildNumber('100.0.0'));
});

for (const platform of ['ios', 'macos']) {
  test(platform + ' upload alone never sets encryption, edits a listing or starts review', async () => {
    const { run, replies, writes, build } = fixture(platform);
    replies['GET builds'].data = [];
    let deliveries = 0;
    const options = { mode: 'upload', env: {}, deliver() {
      deliveries++;
      replies['GET builds'].data = [build];
    } };
    assert.equal((await run(options)).status, 'uploaded');
    assert.equal((await run(options)).status, 'uploaded');
    assert.equal(deliveries, 1);
    assert.deepEqual(writes, {});
  });

  test(platform + ' uploads once, observes processing, attaches the exact build and submits for review', async () => {
    const { run, replies, writes, build, upload } = fixture(platform);
    replies['GET builds'].data = [];
    let uploads = 0;
    const result = await run({
      deliver: (...args) => {
        assert.deepEqual(args, [platform, version, number]);
        uploads++;
        replies['GET apps/' + app + '/buildUploads'].data = [upload];
      },
      pause: async interval => {
        assert.equal(interval, 20000);
        replies['GET builds'].data = [build];
      },
    });
    assert.equal(uploads, 1);
    assert.equal(result.status, 'submitted');
    assert.deepEqual(writes['PATCH builds/build'].attributes, { usesNonExemptEncryption: false });
    assert.deepEqual(writes['POST appStoreVersions'].relationships.build, linked);
    assert.equal(writes['POST appStoreVersions'].attributes.releaseType, 'AFTER_APPROVAL');
    assert.equal(writes['PATCH appStoreVersionLocalizations/en'].attributes.whatsNew, 'Approved release notes');
    // A draft renamed for a newer build drops its stale text.
    assert.equal(writes['PATCH appStoreVersionLocalizations/fr'].attributes.whatsNew, 'Approved release notes');
    assert.equal(writes['POST reviewSubmissions'].attributes.platform, platform === 'ios' ? 'IOS' : 'MAC_OS');
    assert.equal(writes['POST reviewSubmissionItems'].relationships.appStoreVersion.data.id, 'target');
    assert.deepEqual(writes['PATCH reviewSubmissions/draft'].attributes, { submitted: true });
  });
}

test('What\'s New covers every release since the version the App Store shows', async () => {
  const { run, writes } = fixture('ios');
  const asked = [];
  const result = await run({ notesFor: (...args) => { asked.push(args); return '• Since 0.1.1'; } });
  assert.equal(result.status, 'submitted');
  assert.deepEqual(asked, [['IOS', '0.1.2', '0.1.1']]);
  assert.equal(writes['PATCH appStoreVersionLocalizations/en'].attributes.whatsNew, '• Since 0.1.1');
  assert.match(writes['POST appStoreReviewDetails'].attributes.notes, /download manager/);
});

test('a new version keeps the review contact of the version the App Store shows', async () => {
  const { run, replies, writes } = fixture('macos');
  const contact = { contactFirstName: 'Review', contactLastName: 'Desk', contactPhone: '+10000000000',
    contactEmail: 'review@example.com' };
  replies['GET appStoreVersions/old/appStoreReviewDetail'] = { data: { id: 'old-detail', attributes: { ...contact, notes: 'Old' } } };
  assert.equal((await run()).status, 'submitted');
  const { attributes } = writes['POST appStoreReviewDetails'];
  assert.deepEqual({ ...attributes, notes: undefined }, { ...contact, demoAccountRequired: false, notes: undefined });
  assert.match(attributes.notes, /Downloads > BodoDownload/);
});

test('an empty initial listing keeps its metadata and scheduled date', async () => {
  const { run, replies, target, writes } = fixture();
  target.attributes.versionString = '1.0';
  target.attributes.releaseType = 'SCHEDULED';
  target.relationships.build = { data: null };
  replies['GET apps/' + app + '/appStoreVersions'].data = [target];
  assert.equal((await run()).status, 'submitted');
  assert.deepEqual(writes['PATCH appStoreVersions/target'].attributes, { versionString: version });
  assert.ok(!writes['PATCH appStoreVersionLocalizations/en']);
});

test('retry resumes just the target draft, then recognizes an already submitted version', async () => {
  const { run, replies, target, draft, build, writes } = fixture();
  target.attributes.appVersionState = 'READY_FOR_REVIEW';
  build.attributes.usesNonExemptEncryption = false;
  replies['GET apps/' + app + '/appStoreVersions'].data.push(target);
  replies['GET apps/' + app + '/reviewSubmissions'].data = [draft];
  replies['GET reviewSubmissions/draft/items'].data = [item];
  assert.equal((await run({ mode: 'retry' })).status, 'submitted');
  target.attributes.appVersionState = 'IN_REVIEW';
  assert.equal((await run({ mode: 'retry' })).status, 'already-submitted');
  assert.deepEqual(Object.keys(writes), ['POST appStoreReviewDetails', 'PATCH reviewSubmissions/draft']);
});

test('another review and slow processing are deferred without any changes', async () => {
  const { run, replies, target, build, writes } = fixture();
  target.attributes.appVersionState = 'WAITING_FOR_REVIEW';
  target.attributes.versionString = '0.1.1';
  replies['GET apps/' + app + '/appStoreVersions'].data = [target];
  assert.equal((await run()).status, 'deferred');
  build.attributes.processingState = 'PROCESSING';
  let now = 0;
  assert.equal((await run({ now: () => (now += 600000) })).status, 'deferred');
  assert.deepEqual(writes, {});
});

test('missing, failed, foreign and ambiguous builds fail closed', async () => {
  const { run, replies, build, writes } = fixture();
  await assert.rejects(run({ env: {} }), /approved/);
  replies['GET builds'].data = [];
  await assert.rejects(run({ mode: 'retry' }), /No matching Apple delivery/);
  replies['GET builds'].data = [build, build];
  await assert.rejects(run(), /at most one/);
  replies['GET builds'].data = [build];
  build.attributes.processingState = 'INVALID';
  await assert.rejects(run(), /INVALID/);
  build.attributes.processingState = 'VALID';
  replies['GET builds'].included[0].attributes.platform = 'MAC_OS';
  await assert.rejects(run(), /different platform/);
  assert.deepEqual(writes, {});
});

test('never submit unrelated review items or an unexpected build', async () => {
  const { run, replies, writes } = fixture();
  replies['GET reviewSubmissions/draft/items'].data = [item, {}];
  await assert.rejects(run(), /unrelated review items/);
  assert.ok(!writes['PATCH reviewSubmissions/draft']);
  const race = fixture();
  race.replies['GET appStoreVersions/target/relationships/build'] = { data: { id: 'changed' } };
  await assert.rejects(race.run(), /expected build/);
  assert.ok(!race.writes['PATCH reviewSubmissions/draft']);
});

test('only use an explicitly approved declaration for this app and leave conflicting answers intact', async () => {
  const { run, replies, writes, build } = fixture();
  const env = { APPLE_USES_NON_EXEMPT_ENCRYPTION: 'true', APPLE_ENCRYPTION_DECLARATION_ID: 'decl',
    APPLE_WHATS_NEW: 'Approved release notes' };
  const attributes = { appEncryptionDeclarationState: 'IN_REVIEW' };
  replies['GET apps/' + app + '/appEncryptionDeclarations'] = { data: [{ id: 'decl', attributes }] };
  await assert.rejects(run({ env }), /approved encryption declaration/);
  attributes.appEncryptionDeclarationState = 'APPROVED';
  build.attributes.usesNonExemptEncryption = false;
  await assert.rejects(run({ env }), /conflicts/);
  assert.deepEqual(writes, {});
  build.attributes.usesNonExemptEncryption = null;
  assert.equal((await run({ env })).status, 'submitted');
  assert.equal(writes['PATCH builds/build'].relationships.appEncryptionDeclaration.data.id, 'decl');
});

test('a failed or disappearing delivery never counts as pending review', async () => {
  const { run, replies, upload, writes } = fixture();
  replies['GET builds'].data = [];
  const uploads = replies['GET apps/' + app + '/buildUploads'];
  uploads.data = [upload];
  upload.attributes.state.state = 'FAILED';
  await assert.rejects(run(), /FAILED/);
  upload.attributes.state.state = 'PROCESSING';
  await assert.rejects(run({ pause: () => { uploads.data = []; } }), /stopped reporting/);
  assert.deepEqual(writes, {});
});

// A small App Store Connect that keeps its state, so a repeated or lost write has consequences.
function appStore({ interrupt }) {
  const os = 'IOS';
  const state = { uploads: 0, versions: [], submissions: [], details: 0, calls: [], pauses: [] };
  const live = { id: 'live', attributes: { platform: os, versionString: '0.1.1', appVersionState: 'READY_FOR_DISTRIBUTION' } };
  const build = { id: 'build', attributes: { version: number, processingState: 'VALID', expired: false, usesNonExemptEncryption: null },
    relationships: { preReleaseVersion: { data: { id: 'release' } } } };
  const find = (list, path, part = 1) => list.find(entry => entry.id === path.split('/')[part]);
  function answer(method, path, body) {
    const [root, , child] = path.split('/');
    switch (method + ' ' + root + (child ? '/' + child : '')) {
      case 'GET apps': return { data: { id: app, attributes: { bundleId: 'com.bododownload.client' } } };
      case 'GET builds': return { data: state.uploads ? [build] : [], included: [{ id: 'release', attributes: { platform: os, version } }] };
      case 'GET apps/buildUploads': return { data: [] };
      case 'GET apps/appStoreVersions': return { data: structuredClone([live, ...state.versions]) };
      case 'GET apps/reviewSubmissions': return { data: structuredClone(state.submissions.filter(s => s.attributes.state === 'READY_FOR_REVIEW')) };
      case 'GET reviewSubmissions': return { data: structuredClone(find(state.submissions, path)) };
      case 'GET reviewSubmissions/items': return { data: find(state.submissions, path).items
        .map(id => ({ relationships: { appStoreVersion: { data: { id } } } })) };
      case 'GET appStoreVersions/relationships': return linked;
      case 'GET appStoreVersions/appStoreVersionLocalizations': return { data: [{ id: 'en', attributes: { whatsNew: '' } }] };
      case 'GET appStoreVersions/appStoreReviewDetail':
        if (path.includes('live') || !state.details) throw new Error(method + ' ' + path + ' returned 404');
        return { data: { id: 'detail', attributes: {} } };
      case 'PATCH builds': build.attributes.usesNonExemptEncryption = body.attributes.usesNonExemptEncryption; break;
      case 'POST appStoreVersions':
        assert.equal(state.versions.length, 0, 'A second version was created');
        state.versions.push({ id: 'target', attributes: { ...body.attributes, appVersionState: 'PREPARE_FOR_SUBMISSION' }, relationships: { build: linked } });
        return { data: structuredClone(state.versions[0]) };
      case 'POST appStoreReviewDetails': assert.equal(state.details++, 0, 'A second review detail was created'); break;
      case 'POST reviewSubmissions':
        assert.equal(state.submissions.length, 0, 'A second submission was created');
        state.submissions.push({ id: 'draft', attributes: { platform: os, state: 'READY_FOR_REVIEW' }, items: [] });
        return { data: structuredClone(state.submissions[0]) };
      case 'POST reviewSubmissionItems':
        state.submissions[0].items.push('target');
        state.versions[0].attributes.appVersionState = 'READY_FOR_REVIEW';
        break;
      case 'PATCH reviewSubmissions':
        assert.equal(state.submissions[0].attributes.state, 'READY_FOR_REVIEW', 'Submitted twice');
        // The version can keep its old state for a while after the submission changes.
        state.submissions[0].attributes.state = 'WAITING_FOR_REVIEW';
        return { data: structuredClone(state.submissions[0]) };
      case 'PATCH appStoreVersions': case 'PATCH appStoreVersionLocalizations': case 'PATCH appStoreReviewDetails': break;
      default: assert.fail('Unexpected request ' + method + ' ' + path);
    }
    return { data: body };
  }
  const api = async (method, path, body) => {
    const call = method + ' ' + path;
    const outcome = interrupt(state.calls.push(call) - 1, call);
    if (outcome === 'before') throw new Unavailable(call + ' returned 503 from Apple');
    if (outcome !== 'after') return answer(method, path, body);
    // The request got through, but its answer (even a 404) never arrived.
    try { answer(method, path, body); } catch (error) { if (!/404/.test(error.message)) throw error; }
    throw new Unavailable(call + ' got no answer from Apple');
  };
  const run = () => runReview({ api, platform: 'ios', version, mode: 'release',
    env: { APPLE_USES_NON_EXEMPT_ENCRYPTION: 'false', APPLE_WHATS_NEW: 'Notes' }, notesFor: () => '',
    deliver: () => { state.uploads++; }, pause: async ms => { state.pauses.push(ms); } });
  return { state, run };
}

test('losing any single Apple call still ends in one upload, one version and one submitted review', async t => {
  t.mock.method(console, 'log', () => {});
  const clean = appStore({ interrupt: () => {} });
  assert.equal((await clean.run()).status, 'submitted');
  assert.deepEqual(clean.state.pauses, []);
  assert.ok(clean.state.calls.length > 15);
  for (let lost = 0; lost < clean.state.calls.length; lost++) {
    for (const outcome of ['before', 'after']) {
      const { state, run } = appStore({ interrupt: index => index === lost && outcome });
      const label = clean.state.calls[lost] + ' lost ' + outcome;
      assert.equal((await run()).status, 'submitted', label);
      assert.deepEqual([state.uploads, state.versions.length, state.submissions.length], [1, 1, 1], label);
      assert.equal(state.submissions[0].attributes.state, 'WAITING_FOR_REVIEW', label);
      assert.deepEqual(state.submissions[0].items, ['target'], label);
      assert.deepEqual(state.pauses, [15000], label);
    }
  }
});

test('retries stop after four pauses, and an answer that rejects the request is never retried', async t => {
  t.mock.method(console, 'log', () => {});
  const down = appStore({ interrupt: (index, call) => call === 'POST reviewSubmissions' && 'before' });
  await assert.rejects(down.run(), Unavailable);
  assert.deepEqual(down.state.pauses, [15000, 30000, 45000, 60000]);
  assert.equal(down.state.uploads, 1);
  assert.equal(down.state.versions.length, 1);
  const { run, replies } = fixture();
  replies['GET reviewSubmissions/draft/items'] = { get data() { throw new Error('returned 409 STATE_ERROR'); } };
  await assert.rejects(run(), /409/);
});

test('an outage never leads to a second upload when Apple stops listing the first one', async t => {
  t.mock.method(console, 'log', () => {});
  const { run, replies, upload } = fixture();
  replies['GET builds'].data = [];
  const answers = [{ data: [upload] }, null, { data: [] }];
  Object.defineProperty(replies, 'GET apps/' + app + '/buildUploads', { get() {
    const answer = answers.shift();
    if (!answer) throw new Unavailable('returned 503');
    return answer;
  } });
  // The fixture's deliver fails the test if it is ever called.
  await assert.rejects(run({ pause: async () => {} }), /stopped reporting/);
  assert.deepEqual(answers, []);
});

test('an outage right after the upload waits for the delivery instead of uploading again', async t => {
  t.mock.method(console, 'log', () => {});
  const { run, replies, build } = fixture();
  let uploads = 0, lookups = 0;
  Object.defineProperty(replies, 'GET builds', { get() {
    // Not listed, then an outage after the upload, then still not listed, then processed.
    if (++lookups === 2) throw new Unavailable('returned 503');
    return { data: lookups > 3 ? [build] : [], included: [{ id: 'release', attributes: { platform: 'IOS', version } }] };
  } });
  const pauses = [];
  const result = await run({ deliver: () => { uploads++; }, pause: async ms => { pauses.push(ms); } });
  assert.equal(result.status, 'submitted');
  assert.equal(uploads, 1);
  assert.deepEqual(pauses, [15000, 20000]);
});

test('ES256 team tokens and JSON:API requests use the Apple endpoint and surface API errors', async () => {
  const { privateKey, publicKey } = generateKeyPairSync('ec', { namedCurve: 'prime256v1' });
  const api = connect({ ASC_KEY_ID: 'fixture', ASC_ISSUER_ID: 'issuer',
    ASC_KEY_BASE64: Buffer.from(privateKey.export({ format: 'pem', type: 'pkcs8' })).toString('base64') }, async (url, request) => {
    assert.equal(url.href, 'https://api.appstoreconnect.apple.com/v1/reviewSubmissions/draft');
    const [header, payload, signature] = request.headers.Authorization.slice(7).split('.');
    assert.ok(verify('sha256', Buffer.from(header + '.' + payload), { key: publicKey, dsaEncoding: 'ieee-p1363' },
      Buffer.from(signature, 'base64url')));
    const claims = JSON.parse(Buffer.from(payload, 'base64url'));
    assert.equal(claims.iss, 'issuer');
    assert.equal(claims.aud, 'appstoreconnect-v1');
    assert.equal(claims.exp - claims.iat, 120);
    assert.equal(JSON.parse(request.body).data.id, 'draft');
    return Response.json({ errors: [{ code: 'STATE_ERROR', detail: 'Missing metadata' }] }, { status: 409 });
  });
  await assert.rejects(api('PATCH', 'reviewSubmissions/draft', { id: 'draft' }), /409 STATE_ERROR Missing metadata/);
});

test('only outages count as unavailable, including error pages that are not JSON', async () => {
  const { privateKey } = generateKeyPairSync('ec', { namedCurve: 'prime256v1' });
  const get = send => connect({ ASC_KEY_ID: 'fixture', ASC_ISSUER_ID: 'issuer',
    ASC_KEY_BASE64: Buffer.from(privateKey.export({ format: 'pem', type: 'pkcs8' })).toString('base64') }, send)('GET', 'builds');
  const page = status => async () => new Response('<html>Bad gateway</html>', { status });
  for (const send of [page(500), page(502), async () => Response.json({ errors: [{ code: 'UNEXPECTED_ERROR' }] }, { status: 503 }),
    async () => { throw new DOMException('timeout', 'TimeoutError'); },
    async () => new Response(new ReadableStream({ start: stream => stream.error(new Error('reset')) }))]) {
    await assert.rejects(get(send), Unavailable);
  }
  // The review gate reads the status from this message.
  await assert.rejects(get(page(502)), /GET builds returned 502 from Apple/);
  for (const send of [page(401), page(404), page(429), page(200), async () => new Response('null'), async () => Response.json({})]) {
    await assert.rejects(get(send), error => !(error instanceof Unavailable) && !(error instanceof TypeError));
  }
});
