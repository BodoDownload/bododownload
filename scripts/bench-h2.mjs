// Requires Node and OpenSSL. Use a fresh directory for each server process.
// node scripts/bench-h2.mjs --cert-dir "$(mktemp -d)" --size-mib 256 --port 0
// The first JSON line gives the URL, SHA-256 and path to the test CA. Add
// ca.pem to a disposable test client's root certificates only. Remove the
// temporary directory after stopping the server. Each request log has its
// session ID, start and exclusive end. Give each transfer a distinct run label.
// ?run=a&socket=32&latency=20 caps each HTTP/2 connection at 32 MiB/s and
// delays each response by 20 ms. ?run=b&shared=32 shares that rate across
// all requests for the URL. Without a rate, only stream backpressure applies.
// ?run=c&socket=64&first=8 slows only the connection that carried the probe.
// ?run=d&socket=64&late=85 adds 85 ms per block after 85% of range zero.
import { execFileSync } from 'node:child_process';
import { createCipheriv, createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createSecureServer } from 'node:http2';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pipeline } from 'node:stream/promises';
import { setTimeout as sleep } from 'node:timers/promises';
import { parseArgs } from 'node:util';

const { values } = parseArgs({ options: {
  'cert-dir': { type: 'string' },
  'size-mib': { type: 'string', default: '256' },
  port: { type: 'string', default: '0' },
} });
const port = Number(values.port);
const mib = Number(values['size-mib']);
if (!Number.isInteger(port) || port < 0 || port > 65535 || !Number.isInteger(mib) || mib < 1 || mib > 16384) {
  throw new Error('Expected a port from 0 to 65535 and a size from 1 to 16384 MiB');
}
const dir = values['cert-dir'] ? resolve(values['cert-dir']) : mkdtempSync(join(tmpdir(), 'bodo-h2-'));
mkdirSync(dir, { recursive: true });
const ca = join(dir, 'ca.pem');
const log = record => console.log(JSON.stringify(record));

function tls() {
  const cwd = mkdtempSync(join(dir, 'keys-'));
  const openssl = (...args) => execFileSync('openssl', args, { cwd, stdio: 'pipe' });
  try {
    const request = ['req', '-new', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256', '-nodes'];
    const root = openssl(...request, '-x509', '-days', '1', '-subj', '/CN=BodoDownload loopback CA',
      '-addext', 'basicConstraints=critical,CA:TRUE', '-keyout', 'ca.key');
    writeFileSync(join(cwd, 'root.pem'), root);
    openssl(...request, '-subj', '/CN=localhost', '-keyout', 'leaf.key', '-out', 'leaf.csr');
    writeFileSync(join(cwd, 'leaf.ext'),
      'basicConstraints=critical,CA:FALSE\nsubjectAltName=IP:127.0.0.1,DNS:localhost\nextendedKeyUsage=serverAuth\n');
    const cert = openssl('x509', '-req', '-in', 'leaf.csr', '-extfile', 'leaf.ext', '-days', '1',
      '-CA', 'root.pem', '-CAkey', 'ca.key', '-set_serial', '1');
    writeFileSync(ca, root, { flag: 'wx' });
    return { cert, key: readFileSync(join(cwd, 'leaf.key')) };
  } finally {
    rmSync(cwd, { recursive: true });
  }
}

// A seekable, position-dependent test pattern. Generating any range takes
// constant memory, and moving a block to another offset changes the digest.
const size = mib * 1024 * 1024;
const zeros = Buffer.alloc(128 * 1024);
function* blocks(start, end) {
  const iv = Buffer.alloc(16);
  iv.writeBigUInt64BE(BigInt(Math.floor(start / 16)), 8);
  const cipher = createCipheriv('aes-128-ctr', Buffer.alloc(16), iv);
  cipher.update(zeros.subarray(0, start % 16));
  for (let offset = start; offset < end; offset += zeros.length) {
    yield cipher.update(zeros.subarray(0, end - offset));
  }
}
const hash = createHash('sha256');
for (const block of blocks(0, size)) hash.update(block);
const sha256 = hash.digest('hex');
const etag = '"' + sha256 + '"';

function span(range) {
  if (range === undefined) return [0, size];
  const match = /^bytes=(\d+)-(\d*)$/.exec(range);
  if (!match) return null;
  const start = Number(match[1]);
  const end = match[2] ? Math.min(Number(match[2]) + 1, size) : size;
  return start < end ? [start, end] : null;
}

async function* body(stream, start, end, clock, rate, late) {
  let sent = 0;
  for (const block of blocks(start, end)) {
    if (stream.destroyed) return;
    if (late && start === 0 && sent >= end * 0.85) await sleep(late);
    sent += block.length;
    if (rate) {
      // Reserve this block before yielding control to a sibling stream.
      const cost = block.length * 1000 / (rate * 1024 * 1024);
      const now = performance.now();
      // Carry timer imprecision across blocks without banking long idle gaps.
      clock.next = Math.max(clock.next || now, now - 2) + cost;
      const due = clock.next;
      while (due > performance.now()) await sleep(Math.ceil(due - performance.now()));
    }
    yield block;
  }
}

const server = createSecureServer(tls());
const sessions = new Map();
const sharedClocks = new Map();
let nextId = 0;
server.on('session', session => {
  const connection = { id: ++nextId, next: 0, active: 0 };
  sessions.set(session, connection);
  log({ event: 'open', session: connection.id, sessions: sessions.size });
  session.on('error', error => log({ event: 'sessionError', session: connection.id, error: error.message }));
  session.once('close', () => {
    sessions.delete(session);
    log({ event: 'close', session: connection.id, sessions: sessions.size });
  });
});
server.on('stream', async (stream, headers) => {
  const path = headers[':path'];
  const { pathname, searchParams: params } = new URL('https://localhost' + path);
  const socket = Number(params.get('socket'));
  const first = Number(params.get('first'));
  const shared = Number(params.get('shared'));
  const latency = Number(params.get('latency'));
  const late = Number(params.get('late'));
  const fail = status => {
    stream.respond({ ':status': status, ...(status === 416 && { 'content-range': 'bytes */' + size }) });
    stream.end();
  };
  if (pathname !== '/payload.bin') return fail(404);
  if (!['GET', 'HEAD'].includes(headers[':method'])) return fail(405);
  if (![socket, shared, first].every(n => n === 0 || (n >= 0.25 && n <= 65536)) ||
      ![latency, late].every(n => n >= 0 && n <= 10000) || ((socket || first) && shared)) return fail(400);
  const range = headers['if-range'] && headers['if-range'] !== etag ? undefined : headers.range;
  const limits = span(range);
  if (!limits) return fail(416);
  const [start, end] = limits;
  const connection = sessions.get(stream.session);
  if (range === 'bytes=0-0') connection.probe = true;
  const clock = shared ? sharedClocks.get(path) ?? { next: 0, active: 0 } : connection;
  if (shared) sharedClocks.set(path, clock);
  if (clock.active++ === 0) clock.next = 0;
  const request = { run: params.get('run'), session: connection.id, stream: stream.id, start, end };
  const began = performance.now();
  log({ event: 'request', ...request, ms: began });
  try {
    if (latency) await sleep(latency);
    if (stream.destroyed) return;
    stream.respond({
      ':status': range ? 206 : 200, etag, 'accept-ranges': 'bytes',
      'content-length': end - start, 'content-type': 'application/octet-stream',
      ...(range && { 'content-range': 'bytes ' + start + '-' + (end - 1) + '/' + size }),
    });
    if (headers[':method'] === 'HEAD') return stream.end();
    const rate = first && connection.probe ? first : shared || socket;
    await pipeline(body(stream, start, end, clock, rate, late), stream);
  } catch (error) {
    log({ event: 'interrupted', ...request, error: error.message });
  } finally {
    if (--clock.active === 0 && shared) sharedClocks.delete(path);
    log({ event: 'end', ...request, elapsedMs: performance.now() - began });
  }
});
server.listen(port, '127.0.0.1', () => {
  const url = 'https://127.0.0.1:' + server.address().port + '/payload.bin';
  log({ event: 'ready', url, bytes: size, sha256, ca });
});
