import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { readListing, syncListing } from './play-listing.mjs';
import { Deferred } from './play-upload.mjs';

const token = 'fixture-access-token';
const edits = '/androidpublisher/v3/applications/com.bododownload.client/edits';
const edit = edits + '/123';
const listings = edit + '/listings/en-US';
const commit = 'POST ' + edit + ':commit?changesInReviewBehavior=ERROR_IF_IN_REVIEW';
const listing = {
  language: 'en-US', title: 'BodoDownload', shortDescription: 'Short', fullDescription: 'Full',
  contactEmail: 'store@example.com', contactWebsite: 'https://example.com', images: {},
};
const inReview = { error: { message: 'You already have changes in review.' } };

// Play as this listing expects it. `text` and `committed` answer the listing read and the commit.
function fixture(t, { text = Response.json(listing), committed = Response.json({ id: '123' }) } = {}) {
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (url, { method, headers }) => {
    assert.equal(headers.Authorization, 'Bearer ' + token);
    const call = method + ' ' + url.slice('https://androidpublisher.googleapis.com'.length);
    calls.push(call);
    switch (call) {
      case 'POST ' + edits: return Response.json({ id: '123' });
      case 'GET ' + edit + '/details': return Response.json({ defaultLanguage: 'en-US', ...listing });
      case 'GET ' + listings: if (text instanceof Error) throw text; return text;
      case 'PUT ' + listings: return Response.json({});
      case commit: return committed;
      case 'DELETE ' + edit: return new Response(null, { status: 204 });
      default: return assert.fail('Unexpected Play request ' + call);
    }
  });
  return { calls, run: () => syncListing(token, listing) };
}

test('the committed Play listing fits Play’s limits', () => {
  const listing = readListing();
  assert.equal(listing.language, 'en-US');
  assert.equal(listing.images.icon.length, 1);
  assert.equal(listing.images.featureGraphic.length, 1);
  assert.ok(listing.images.phoneScreenshots.length >= 2);
  for (const files of Object.values(listing.images)) for (const file of files) assert.match(file.sha256, /^[a-f0-9]{64}$/);
});

test('a matching listing commits nothing', async t => {
  const { run, calls } = fixture(t);
  assert.match(await run(), /already matches/);
  assert.ok(!calls.includes(commit));
  assert.equal(calls.at(-1), 'DELETE ' + edit);
});

test('a language without a listing gets its text', async t => {
  const { run, calls } = fixture(t, { text: Response.json({ error: {} }, { status: 404 }) });
  assert.match(await run(), /updated: listing text/);
  assert.deepEqual(calls.slice(-2), ['PUT ' + listings, commit]);
});

test('a failed listing read stops before any change', async t => {
  for (const text of [401, 403, 429, 500, 503].map(status => Response.json({ error: {} }, { status })).concat(new Error('timeout'))) {
    const { run, calls } = fixture(t, { text });
    await assert.rejects(run(), text instanceof Error ? /Could not reach/ : new RegExp('HTTP ' + text.status));
    assert.ok(!calls.some(call => call.startsWith('PUT ') || call === commit));
    assert.equal(calls.at(-1), 'DELETE ' + edit);
  }
});

test('a listing change waits for a review in progress', async t => {
  const { run, calls } = fixture(t, {
    text: Response.json({ ...listing, title: 'Old title' }), committed: Response.json(inReview, { status: 400 }),
  });
  await assert.rejects(run(), Deferred);
  assert.equal(calls.at(-1), 'DELETE ' + edit);
});

test('the command reports a deferred listing as 75 and every other failure as 1', () => {
  // Answer the first request in the child process, so it never reaches Google.
  const cli = (status, body) => spawnSync(process.execPath, ['--import', 'data:text/javascript,' + encodeURIComponent(
    `globalThis.fetch = async () => Response.json(${JSON.stringify(body)}, { status: ${status} });`),
  'scripts/play-listing.mjs'], { encoding: 'utf8', env: { PLAY_ACCESS_TOKEN: token } });
  assert.equal(cli(400, inReview).status, 75);
  const failed = cli(503, { error: {} });
  assert.equal(failed.status, 1);
  assert.match(failed.stderr, /HTTP 503/);
});

test('the workflow delivers the build first and leaves the listing alone while that build waits', () => {
  const workflow = readFileSync('.github/workflows/stores.yml', 'utf8');
  const build = workflow.indexOf('node scripts/play-upload.mjs');
  const listing = workflow.indexOf('node scripts/play-listing.mjs');
  assert.ok(build > 0 && listing > build);
  assert.match(workflow.slice(build, listing), /echo 'deferred=true' >> "\$GITHUB_OUTPUT"[^]*\n {8}if: steps\.upload\.outputs\.deferred != 'true'\n/);
});
