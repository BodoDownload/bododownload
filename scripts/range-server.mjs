// Serve one random file with ranges for check-windows-update.ps1. It stays slow until a file
// named "fast" appears in the folder, so the first app can be stopped halfway.
import { createHash, randomBytes } from 'node:crypto';
import { existsSync, renameSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

const [folder, size] = process.argv.slice(2);
const data = randomBytes(Number(size));
const server = createServer(async (request, response) => {
  const range = /^bytes=(\d+)-(\d*)$/.exec(request.headers.range ?? '');
  const start = range ? Number(range[1]) : 0;
  const end = Math.min(range?.[2] ? Number(range[2]) : data.length - 1, data.length - 1);
  response.writeHead(range ? 206 : 200, {
    'Accept-Ranges': 'bytes', 'Content-Length': end - start + 1, 'Content-Type': 'application/octet-stream',
    ETag: '"v1"', ...(range && { 'Content-Range': `bytes ${start}-${end}/${data.length}` }),
  });
  if (request.method !== 'HEAD') {
    for (let at = start; at <= end && !response.destroyed; at += 65536) {
      response.write(data.subarray(at, Math.min(at + 65536, end + 1)));
      await sleep(existsSync(join(folder, 'fast')) ? 0 : 120);
    }
  }
  response.end();
});
server.listen(0, '127.0.0.1', () => {
  const ready = join(folder, 'server.json');
  writeFileSync(ready + '.tmp', JSON.stringify({
    url: `http://127.0.0.1:${server.address().port}/trail-map.zip`,
    sha256: createHash('sha256').update(data).digest('hex').toUpperCase(),
  }));
  renameSync(ready + '.tmp', ready);
});
