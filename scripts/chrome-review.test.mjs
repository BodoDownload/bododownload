import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { test } from 'node:test';
import { submit } from './chrome-review.mjs';

const itemId = 'kkeibjlcjfamjfmbkabdkfihmlebfkjc';
const name = 'publishers/8a70de3d-edfb-4e56-babe-bd3f6f6dd3e8/items/' + itemId;
const live = { publishedItemRevisionStatus: { state: 'PUBLISHED', distributionChannels: [{ crxVersion: '0.1.0' }] } };
const review = { ...live, submittedItemRevisionStatus: { state: 'PENDING_REVIEW', distributionChannels: [{ crxVersion: '0.1.2' }] } };
const success = { uploadState: 'SUCCEEDED', crxVersion: '0.1.2' };
function packaged(key) {
  return execFileSync('python3', ['-c', [
    'import sys,zipfile,io', 'buf=io.BytesIO()', 'with zipfile.ZipFile(buf,"w") as z: z.writestr("manifest.json",sys.stdin.read())',
    'sys.stdout.buffer.write(buf.getvalue())'
  ].join('\n')], {input: JSON.stringify({name:'BodoDownload',version:'0.1.2',key})});
}
const zip = packaged();

function fixture(t, responses, options) {
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (url, init) => {
    const operation = url.split(':').at(-1);
    calls.push(operation);
    assert.equal(url, 'https://chromewebstore.googleapis.com' + (operation === 'upload' ? '/upload' : '') + '/v2/' + name + ':' + operation);
    assert.equal(init.method, operation === 'fetchStatus' ? 'GET' : 'POST');
    assert.equal(init.headers.Authorization, 'Bearer fixture');
    assert.equal(init.redirect, 'error');
    if (operation === 'publish') assert.deepEqual(JSON.parse(init.body), {publishType:'DEFAULT_PUBLISH'});
    if (operation === 'upload') assert.deepEqual(init.body, zip);
    const data = responses.shift();
    assert.ok(data);
    return Response.json({ name, itemId, ...data }, {status: data.error ? 403 : 200});
  });
  return {calls, run: () => submit({zip, token: 'fixture', version:'0.1.2', sameSource: () => false, pause: async () => {}, ...options})};
}

test('sends the new version for review and verifies its Google status', async t => {
  const {calls, run} = fixture(t, [live, success, {state:'PENDING_REVIEW'}, live, review]);
  assert.match(await run(), /0.1.2 PENDING_REVIEW/);
  assert.deepEqual(calls, ['fetchStatus','upload','publish','fetchStatus','fetchStatus']);
});
test('checks async uploads before publication', async t => {
  const {run} = fixture(t, [live, {uploadState:'IN_PROGRESS'}, {...live,lastAsyncUploadState:'SUCCEEDED'}, {state:'PENDING_REVIEW'}, review]);
  assert.match(await run(), /PENDING_REVIEW/);
});
for (const [label, status, options, message] of [
  ['in review',review,{},/already in review/],
  ['older review',review,{version:'0.1.3'},/next scheduled/],
  ['identical source',live,{sameSource: () => true},/No extension changes/],
  ['published',live,{version:'0.1.0'},/already published/],
]) {
  test('does not submit a duplicate for ' + label, async t => {
    const {calls,run} = fixture(t,[status],options);
    assert.match(await run(), message);
    assert.deepEqual(calls, ['fetchStatus']);
  });
}
for (const [label, responses, options, error] of [
  ['incorrect ID',[{itemId:'different'}],{},/Unexpected Chrome item/],
  ['policy issue',[{...live, warned:true}],{},/policy/],
  ['rejection',[{...live,submittedItemRevisionStatus:{state:'REJECTED'}}],{},/REJECTED/],
  ['staged approval',[{...live,submittedItemRevisionStatus:{state:'STAGED'}}],{},/STAGED/],
  ['manual install package',[live],{zip:packaged('other')},/bundled key/],
  ['failed upload',[live,{uploadState:'FAILED'}],{},/not confirmed/],
  ['wrong upload version',[live,{...success,crxVersion:'0.1.3'}],{},/version/],
  ['newer release',[live],{version:'0.0.9'},/newer/],
  ['permission failure',[{error:{status:'PERMISSION_DENIED'}}],{},/403/],
]) {
  test('stops before publish on ' + label, async t => {
    const {calls,run} = fixture(t,responses,options);
    await assert.rejects(run(),error);
    assert.ok(!calls.includes('publish'));
  });
}
