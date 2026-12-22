import assert from 'node:assert/strict';
import { test } from 'node:test';
import { microsoftReview, submit } from './microsoft-store.mjs';

const tag = 'v0.1.10';
const env = {
  MICROSOFT_STORE_PRODUCT_ID: '00000000-0000-0000-0000-000000000001',
  MICROSOFT_STORE_TENANT_ID: '00000000-0000-0000-0000-000000000002',
  MICROSOFT_STORE_CLIENT_ID: '00000000-0000-0000-0000-000000000003',
  MICROSOFT_STORE_SELLER_ID: '12345',
  MICROSOFT_STORE_CLIENT_SECRET: 'test&secret+value',
};
const product = '/submission/v1/product/' + env.MICROSOFT_STORE_PRODUCT_ID;
const downloads = 'https://github.com/BodoDownload/bododownload/releases/download/';
const packageUrl = downloads + tag + '/bododownload-' + tag + '-windows-x64-store-setup.exe';
const exe = {
  packageId: 'pack1', packageType: 'exe', architectures: ['X64'],
  packageUrl: downloads + 'v0.1.9/bododownload-v0.1.9-windows-x64-store-setup.exe',
  isSilentInstall: false, installerParameters: '/S', languages: ['en-us'],
};

function fixture(overrides = {}) {
  const calls = [], logs = [], waits = [];
  const responses = {
    'GET status': [{ isReady: true }, { isReady: false }, { isReady: true }],
    'GET packages': [
      { packages: [{ ...exe, packageId: 'pack2', architectures: ['Arm64'] }, exe] },
      { packages: [{ ...exe, packageUrl }] },
    ],
    'PATCH packages/pack1': [{ ongoingSubmissionId: '' }],
    'POST packages/commit': [{ pollingUrl: product + '/status' }],
    'POST submit': [{ submissionId: '123' }],
    'GET submission/123/status': [{ publishingStatus: 'INPROGRESS', hasFailed: false }],
    ...overrides,
  };
  async function request(url, options) {
    assert.equal(options.redirect, 'error');
    assert.ok(options.signal instanceof AbortSignal);
    if (url === 'https://api.github.com/repos/BodoDownload/bododownload/releases/latest') {
      assert.deepEqual(options.headers, overrides.github && { Authorization: 'Bearer ' + overrides.github });
      return Response.json(overrides.release ?? {
        tag_name: tag, assets: [{ browser_download_url: packageUrl, state: 'uploaded', size: 150000000 }],
      });
    }
    // Neither Entra nor Partner Center may ever see the GitHub token.
    if (overrides.github) {
      assert.ok(!(url + JSON.stringify(options.headers ?? {}) + (options.body ?? '')).includes(overrides.github));
    }
    if (url === `https://login.microsoftonline.com/${env.MICROSOFT_STORE_TENANT_ID}/oauth2/v2.0/token`) {
      assert.equal(options.method, 'POST');
      assert.deepEqual(Object.fromEntries(options.body), {
        grant_type: 'client_credentials', client_id: env.MICROSOFT_STORE_CLIENT_ID,
        client_secret: env.MICROSOFT_STORE_CLIENT_SECRET, scope: 'https://api.store.microsoft.com/.default',
      });
      return Response.json({ access_token: 'fixture-token' });
    }
    const prefix = 'https://api.store.microsoft.com' + product + '/';
    assert.ok(url.startsWith(prefix));
    assert.equal(options.headers.Authorization, 'Bearer fixture-token');
    assert.equal(options.headers['X-Seller-Account-Id'], env.MICROSOFT_STORE_SELLER_ID);
    if (options.method === 'PATCH') assert.deepEqual(JSON.parse(options.body), { packageUrl });
    else assert.equal(options.body, undefined);
    const call = options.method + ' ' + url.slice(prefix.length);
    calls.push(call);
    const next = responses[call]?.shift();
    assert.ok(next, 'Unexpected call ' + call);
    return next instanceof Response ? next : Response.json({ isSuccess: true, responseData: next });
  }
  const run = (version = tag, settings = env) => submit(version, settings, {
    request, wait: ms => waits.push(ms), log: line => logs.push(line),
  });
  return { calls, logs, waits, run, request };
}

test('patch just the x64 EXE URL, wait for upload, recheck the draft and report the actual submission', async () => {
  const { run, calls, logs, waits } = fixture();
  await run();
  assert.deepEqual(calls, [
    'GET status', 'GET packages', 'PATCH packages/pack1', 'POST packages/commit',
    'GET status', 'GET status', 'GET packages', 'POST submit', 'GET submission/123/status',
  ]);
  assert.deepEqual(waits, [10000]);
  assert.match(logs.at(-1), /123 is INPROGRESS/);
  assert.doesNotMatch(logs.join(' '), /secret|token|PUBLISHED/);
});

test('only GitHub receives the workflow token', async () => {
  const github = 'fixture-github-token';
  const { run, calls, logs } = fixture({ github });
  await run(tag, { ...env, GH_TOKEN: github });
  assert.ok(calls.includes('POST submit'));
  assert.ok(!logs.join(' ').includes(github));
  // An empty setting sends no header, so the script still works without a token.
  await fixture().run(tag, { ...env, GH_TOKEN: '' });
  // The fixture rejects a lookup that drops the token.
  await assert.rejects(fixture({ github }).run(), assert.AssertionError);
});

test('invalid inputs, stale tags and direct installers never reach Partner Center', async () => {
  const { run, calls } = fixture({ release: { tag_name: tag, assets: [
    { browser_download_url: packageUrl.replace('-store', ''), size: 1000, state: 'uploaded' },
  ] } });
  await assert.rejects(run('v0.1.10-rc'), /Usage/);
  await assert.rejects(run(tag, { ...env, MICROSOFT_STORE_CLIENT_SECRET: '' }), /CLIENT_SECRET/);
  await assert.rejects(run(), /Latest public release/);
  await assert.rejects(fixture().run('v0.1.9'), /Latest public release/);
  assert.deepEqual(calls, []);
});

test('defer an active review, submit on the next ready run and skip the same URL thereafter', async () => {
  const busy = fixture({ 'GET status': [{ isReady: false, ongoingSubmissionId: '321' }] });
  await busy.run();
  assert.deepEqual(busy.calls, ['GET status']);
  assert.match(busy.logs.at(-1), /^::notice::.*321.*Deferring/);
  const ready = fixture();
  await ready.run();
  assert.ok(ready.calls.includes('POST submit'));
  const same = fixture({ 'GET packages': [{ packages: [{ ...exe, packageUrl }] }] });
  await same.run();
  assert.deepEqual(same.calls, ['GET status', 'GET packages']);
  assert.match(same.logs.at(-1), /^::warning::.*Skipping duplicate/);
});

test('reject unready, unrelated or ambiguous drafts without modifying them', async () => {
  for (const overrides of [
    { 'GET status': [{ isReady: false }] },
    ...[[exe, exe], [], [{ ...exe, packageType: 'msi' }], [{ ...exe, installerParameters: '/s' }],
      [{ ...exe, packageUrl: 'https://example.com/other.exe' }]]
      .map(packages => ({ 'GET packages': [{ packages }] })),
  ]) {
    const { run, calls } = fixture(overrides);
    await assert.rejects(run());
    assert.ok(calls.every(c => c.startsWith('GET ')));
  }
});

test('API failures, unknown state, changed package or timeout block submission', async () => {
  for (const [overrides, error] of [
    [{ 'GET status': [new Response('missing', { status: 404 })] }, /HTTP 404/],
    [{ 'GET status': [new Response('')] }, /invalid JSON/],
    [{ 'PATCH packages/pack1': [Response.json({ isSuccess: false, errors: [{ code: 'rejected' }] })] }, /rejected/],
    [{ 'POST packages/commit': [new Response('unavailable', { status: 503 })] }, /HTTP 503/],
    [{ 'GET status': [{ isReady: true }, {}] }, /Unknown/],
    [{ 'GET packages': [{ packages: [exe] }, { packages: [exe] }] }, /draft changed/],
    [{
      'GET status': [{ isReady: true }, ...Array(60).fill({ isReady: false })],
      'GET packages': [{ packages: [exe] }, ...Array(59).fill({ packages: [{ ...exe, packageUrl }] })],
    }, /timed out/],
  ]) {
    const { run, calls } = fixture(overrides);
    await assert.rejects(run(), error);
    assert.ok(!calls.includes('POST submit'));
  }
});

test('never repeat an ambiguous or failed submission', async () => {
  for (const overrides of [
    { 'POST submit': [{}] },
    { 'GET submission/123/status': [{ publishingStatus: 'FAILED', hasFailed: true }] },
    { 'GET submission/123/status': [{ publishingStatus: 'UNKNOWN', hasFailed: false }] },
  ]) {
    const { run, calls } = fixture(overrides);
    await assert.rejects(run(), /Partner Center/);
    assert.equal(calls.filter(c => c === 'POST submit').length, 1);
  }
});

test('review guard only queries draft status and fails closed on ambiguous status', async () => {
  for (const ongoingSubmissionId of ['234', '', undefined]) {
    const { calls, request } = fixture({ 'GET status': [{ isReady: true, ongoingSubmissionId }] });
    if (ongoingSubmissionId == null) await assert.rejects(microsoftReview(env, request));
    else assert.equal((await microsoftReview(env, request)).clear, ongoingSubmissionId === '');
    assert.deepEqual(calls, ['GET status']);
  }
});

test('a product ID alone is not connected yet, while any partial API setup holds releases', async () => {
  const { MICROSOFT_STORE_PRODUCT_ID, ...connection } = env;
  const offline = () => assert.fail('No request expected');
  const none = await microsoftReview({}, offline);
  assert.deepEqual([none.clear, none.state], [true, 'not configured, excluded']);
  // GitHub passes unset variables and secrets as empty strings.
  const unset = Object.fromEntries(Object.keys(connection).map(key => [key, '']));
  const product = await microsoftReview({ ...unset, MICROSOFT_STORE_PRODUCT_ID }, offline);
  assert.equal(product.clear, true);
  assert.match(product.state, /API not connected/);
  assert.notEqual(product.state, none.state);

  await assert.rejects(microsoftReview({ MICROSOFT_STORE_PRODUCT_ID: 'not-a-guid' }, offline), /PRODUCT_ID/);
  await assert.rejects(microsoftReview(connection, offline), /PRODUCT_ID/);
  for (const key of Object.keys(connection)) {
    await assert.rejects(microsoftReview({ MICROSOFT_STORE_PRODUCT_ID, [key]: env[key] }, offline), /Missing or invalid/);
    await assert.rejects(microsoftReview({ ...env, [key]: '' }, offline), new RegExp(key));
  }
});
