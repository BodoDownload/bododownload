import assert from 'node:assert/strict';
import test from 'node:test';
import { bigTime } from '../../lib/format/flow.ts';

test('the large time left carries rounded minutes into the next hour', () => {
  for (const [seconds, value] of [[3600, '1:00'], [7169, '1:59'], [7170, '2:00'], [7199, '2:00'], [7200, '2:00']]) {
    assert.deepEqual(bigTime(seconds), { value, unit: 'h' }, String(seconds));
  }
  assert.deepEqual(bigTime(120), { value: '2', unit: 'min' });
});

test('the sample browser offer adds its download outside the app', async () => {
  globalThis.location = { hash: '#offer' };
  const { acceptBrowserDownload, listDownloads, takeIncomingDownload } = await import('../../lib/api/downloads.ts');
  const offer = await takeIncomingDownload();
  const added = await acceptBrowserDownload(offer.offerId, { url: offer.url, directory: 'Downloads', fileName: offer.fileName });
  assert.equal(added.fileName, offer.fileName);
  assert.equal(added.state, 'queued');
  assert.ok((await listDownloads()).some(item => item.id === added.id));
});
