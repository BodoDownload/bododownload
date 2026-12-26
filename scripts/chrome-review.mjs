// Use the same Chrome Web Store item for every release. The unpacked extension has a different key.
import { execFileSync } from 'node:child_process';
import { appendFileSync, readFileSync } from 'node:fs';
import { setTimeout as sleep } from 'node:timers/promises';

const id = 'kkeibjlcjfamjfmbkabdkfihmlebfkjc';
const name = 'publishers/8a70de3d-edfb-4e56-babe-bd3f6f6dd3e8/items/' + id;
const base = 'https://chromewebstore.googleapis.com';
const versionPattern = /^\d{1,5}\.\d{1,5}\.\d{1,5}$/;

function revisionVersion(revision) {
  const channels = revision?.distributionChannels;
  if (channels?.length !== 1 || !versionPattern.test(channels[0].crxVersion)) {
    throw new Error('Expected one Chrome distribution channel with a version.');
  }
  return channels[0].crxVersion;
}

function unchanged(previous, next) {
  // Only compare versions whose source is in the local release history.
  const git = (...args) => execFileSync('git', args, { encoding: 'utf8' }).trim();
  const old = 'refs/tags/v' + previous;
  if (!git('tag', '-l', 'v' + previous)) return false;
  return !git('diff', '--name-only', old, 'refs/tags/v' + next, '--',
    'browser/chrome', ':(exclude)browser/chrome/test', 'scripts/package-extension.sh');
}

function validatePackage(zip, version) {
  const raw = execFileSync('python3', ['-c',
    'import io,sys,zipfile; sys.stdout.buffer.write(zipfile.ZipFile(io.BytesIO(sys.stdin.buffer.read())).read("manifest.json"))'
  ], {input: zip});
  const manifest = JSON.parse(raw);
  if (manifest.name !== 'BodoDownload' || manifest.version !== version || 'key' in manifest) {
    throw new Error('Expected the BodoDownload Web Store ZIP with the release version and no bundled key.');
  }
}

function chromeClient(token) {
  if (!token) throw new Error('Missing Chrome authorization.');
  return async function api(operation, body) {
    const upload = operation === 'upload';
    const path = (upload ? '/upload' : '') + '/v2/' + name + ':' + operation;
    const headers = { Authorization: 'Bearer ' + token };
    if (body) headers['Content-Type'] = upload ? 'application/zip' : 'application/json';
    const result = await fetch(base + path, {
      method: body ? 'POST' : 'GET', headers, body, redirect: 'error', signal: AbortSignal.timeout(60000)
    });
    const response = await result.json().catch(() => null);
    if (!result.ok) throw new Error('Chrome ' + operation + ' failed (HTTP ' + result.status + ', ' +
      (response?.error?.status ?? 'unknown error') + '). Check the publisher settings and package.');
    if (response?.itemId !== id || (response.name && response.name !== name)) throw new Error('Unexpected Chrome item.');
    if (response.takenDown || response.warned) throw new Error('Resolve the Chrome policy warning before publishing.');
    return response;
  };
}

export async function chromeReview(token) {
  const status = await chromeClient(token)('fetchStatus');
  const pending = status.submittedItemRevisionStatus;
  const live = status.publishedItemRevisionStatus;
  if (pending != null) {
    return { store: 'Chrome', clear: false, waiting: pending.state === 'PENDING_REVIEW', state: pending.state ?? 'unknown submission' };
  }
  if (status.lastAsyncUploadState && status.lastAsyncUploadState !== 'SUCCEEDED') {
    return { store: 'Chrome', clear: false, state: status.lastAsyncUploadState };
  }
  revisionVersion(live);
  return { store: 'Chrome', clear: live.state === 'PUBLISHED', state: live.state };
}

export async function submit({ version, zip, token, sameSource = unchanged, pause = sleep }) {
  if (!token || !versionPattern.test(version)) throw new Error('Missing Chrome authorization or invalid version.');
  const api = chromeClient(token);
  const current = await api('fetchStatus');
  const published = current.publishedItemRevisionStatus;
  const pending = current.submittedItemRevisionStatus;
  if (pending) {
    if (pending.state !== 'PENDING_REVIEW') throw new Error('Check Chrome submission state ' + pending.state);
    const waiting = revisionVersion(pending);
    return waiting === version ? 'Chrome ' + version + ' is already in review.' :
      'Chrome ' + waiting + ' is in review. Recheck ' + version + ' on the next scheduled run.';
  }
  if (published?.state !== 'PUBLISHED') throw new Error('The public BodoDownload item must already exist.');
  const live = revisionVersion(published);
  if (live === version) return 'Chrome ' + live + ' is already published.';
  if (live.localeCompare(version, 'en', {numeric: true}) > 0) throw new Error('A newer Chrome build is already published.');
  if (sameSource(live, version)) return 'No extension changes since Chrome ' + live + '.';
  if (current.lastAsyncUploadState === 'IN_PROGRESS') throw new Error('Another Chrome upload is running.');
  validatePackage(zip, version);
  const uploaded = await api('upload', zip);
  if (uploaded.crxVersion && uploaded.crxVersion !== version) throw new Error('Unexpected Chrome upload version.');
  let state = uploaded.uploadState;
  for (let n = 1; state === 'IN_PROGRESS' && n <= 30; n++) {
    await pause(5000);
    const status = await api('fetchStatus');
    if (status.submittedItemRevisionStatus) throw new Error('Chrome submission changed during upload.');
    state = status.lastAsyncUploadState;
    console.log('Chrome upload check', n, state);
  }
  if (state !== 'SUCCEEDED') throw new Error('Chrome upload was not confirmed: ' + state);
  const sent = await api('publish', JSON.stringify({publishType: 'DEFAULT_PUBLISH'}));
  if (!['PENDING_REVIEW', 'PUBLISHED'].includes(sent.state)) throw new Error('Unexpected Chrome response: ' + sent.state);
  for (const delay of [0, 3000, 5000, 10000]) {
    if (delay) await pause(delay);
    const status = await api('fetchStatus');
    const revision = status.submittedItemRevisionStatus ?? status.publishedItemRevisionStatus;
    if (['PENDING_REVIEW', 'PUBLISHED'].includes(revision?.state) && revisionVersion(revision) === version) {
      return 'Chrome ' + version + ' ' + revision.state;
    }
  }
  throw new Error('Chrome received the request but the release version is unconfirmed. Check status before retrying.');
}

if (import.meta.main) {
  const status = await submit({version: process.argv[2], zip: readFileSync(process.argv[3]), token: process.env.CHROME_ACCESS_TOKEN});
  console.log(status);
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, status + '\n');
}
