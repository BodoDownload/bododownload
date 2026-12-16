import assert from 'node:assert/strict';
import test from 'node:test';
import { readListing } from './play-listing.mjs';

test('the committed Play listing fits Play’s limits', () => {
  const listing = readListing();
  assert.equal(listing.language, 'en-US');
  assert.equal(listing.images.icon.length, 1);
  assert.equal(listing.images.featureGraphic.length, 1);
  assert.ok(listing.images.phoneScreenshots.length >= 2);
  for (const files of Object.values(listing.images)) for (const file of files) assert.match(file.sha256, /^[a-f0-9]{64}$/);
});
