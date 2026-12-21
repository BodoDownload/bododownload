// The manifest binds the exact ZIPs uploaded by Package, including their GitHub artifact IDs.
import { createPrivateKey, createPublicKey, sign, verify } from 'node:crypto';
import { appendFileSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const repository = 'BodoDownload/bododownload';
const repositoryId = 1494130157;
const branch = 'development';
const packages = [
  'windows-x64', 'macos-arm64', 'linux-arm64', 'linux-x64',
  'android-arm64', 'ios-simulator-arm64', 'browser-extension',
  'cli-windows-x64', 'cli-macos-universal', 'cli-linux-arm64', 'cli-linux-x64',
];
const positive = value => Number.isSafeInteger(value) && value > 0;

function verifiedBuild(listing, env) {
  const build = Number(env.GITHUB_RUN_NUMBER);
  const run = Number(env.GITHUB_RUN_ID);
  const commit = env.GITHUB_SHA;
  if (env.GITHUB_REPOSITORY !== repository || env.GITHUB_REPOSITORY_ID !== String(repositoryId)
      || env.GITHUB_REF !== `refs/heads/${branch}` || !/^[0-9a-f]{40}$/.test(commit)
      || !positive(build) || String(build) !== env.GITHUB_RUN_NUMBER
      || !positive(run) || String(run) !== env.GITHUB_RUN_ID) {
    throw new Error('Unexpected development build');
  }
  if (listing.total_count !== packages.length || !Array.isArray(listing.artifacts)
      || listing.artifacts.length !== packages.length) {
    throw new Error(`Expected exactly ${packages.length} tester artifacts`);
  }
  const ids = new Set();
  // Use fixed field and platform order regardless of the order returned by GitHub.
  const artifacts = packages.map(platform => {
    const name = `bododownload-${platform}`;
    const item = listing.artifacts.find(entry => entry.name === name);
    const source = item?.workflow_run;
    if (source?.id !== run || source.repository_id !== repositoryId || source.head_repository_id !== repositoryId
        || source.head_sha !== commit || source.head_branch !== branch || item.expired !== false
        || !positive(item.id) || ids.has(item.id) || !positive(item.size_in_bytes)
        || item.size_in_bytes > 128 * 1024 * 1024 || typeof item.digest !== 'string'
        || !/^sha256:[a-f0-9]{64}$/.test(item.digest)) {
      throw new Error(`Invalid or missing tester artifact: ${name}`);
    }
    ids.add(item.id);
    return { name, id: item.id, size: item.size_in_bytes, sha256: item.digest.slice(7) };
  });
  return { repository, branch, build, run, commit, artifacts };
}

export function signDev(listing, env, pin) {
  if (env.GITHUB_EVENT_NAME !== 'push') throw new Error('Only development pushes can be signed');
  const manifest = Buffer.from(JSON.stringify(verifiedBuild(listing, env)));
  if (!env.DEV_UPDATE_SIGNING_KEY) throw new Error('Missing DEV_UPDATE_SIGNING_KEY');
  const key = createPrivateKey({ key: env.DEV_UPDATE_SIGNING_KEY, format: 'pem', type: 'pkcs8' });
  const publicKey = createPublicKey({ key: pin, format: 'der', type: 'spki' });
  if (key.asymmetricKeyType !== 'ed25519' || publicKey.asymmetricKeyType !== 'ed25519') {
    throw new Error('Expected Ed25519 development keys');
  }
  const signature = sign(null, manifest, key);
  if (!verify(null, manifest, publicKey, signature)) throw new Error('Dev signature does not match the app key');
  return { manifest: manifest.toString('base64'), signature: signature.toString('base64') };
}

function summary({ commit, run, artifacts }) {
  const url = `https://github.com/${repository}/actions/runs/${run}/artifacts`;
  return [
    `### BodoDownload Dev · ${commit.slice(0, 10)}`,
    '',
    'Sign in to GitHub to download. Links expire in seven days. Use test data only.',
    'Desktop packages are unsigned. Android uses a debug key. iOS requires an Apple Silicon simulator.',
    'For terminal use, choose a CLI download, unzip it and extract the archive inside.',
    '',
    '| Download | SHA-256 of the artifact ZIP |',
    '|---|---|',
    ...artifacts.map(({ name, id, sha256 }) => `| [${name.slice('bododownload-'.length)}](${url}/${id}) | \`${sha256}\` |`),
    '',
  ].join('\n');
}

if (import.meta.main) {
  const temp = process.env.RUNNER_TEMP;
  const listing = JSON.parse(readFileSync(join(temp, 'artifacts.json'), 'utf8'));
  if (process.argv[2] === 'summary') {
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary(verifiedBuild(listing, process.env)));
  } else if (process.argv[2] === 'sign') {
    const pin = readFileSync(new URL('../crates/slint-app/src/updates/dev-public.der', import.meta.url));
    const envelope = signDev(listing, process.env, pin);
    writeFileSync(join(temp, 'dev-update.json'), JSON.stringify(envelope), { flag: 'wx' });
  } else {
    throw new Error('Expected summary or sign');
  }
}
