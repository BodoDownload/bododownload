import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { generateKeyPairSync, verify } from 'node:crypto';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { signDev } from './sign-dev.mjs';

const { privateKey, publicKey } = generateKeyPairSync('ed25519');
const pin = publicKey.export({ format: 'der', type: 'spki' });
const env = {
  GITHUB_REPOSITORY: 'BodoDownload/bododownload',
  GITHUB_REPOSITORY_ID: '1494130157',
  GITHUB_EVENT_NAME: 'push',
  GITHUB_REF: 'refs/heads/development',
  GITHUB_RUN_NUMBER: '341',
  GITHUB_RUN_ID: '12345678901',
  GITHUB_SHA: 'abc1'.repeat(10),
  DEV_UPDATE_SIGNING_KEY: privateKey.export({ format: 'pem', type: 'pkcs8' }),
};
const artifacts = [
  'bododownload-windows-x64', 'bododownload-macos-arm64', 'bododownload-linux-arm64', 'bododownload-linux-x64',
  'bododownload-android-arm64', 'bododownload-ios-simulator-arm64', 'bododownload-browser-extension',
  'bododownload-cli-windows-x64', 'bododownload-cli-macos-universal',
  'bododownload-cli-linux-arm64', 'bododownload-cli-linux-x64',
].map((name, i) => ({ name, id: 5000000000 + i, size: 1000 + i, sha256: i.toString(16).padStart(64, '0') }));

function fixture() {
  return {
    total_count: artifacts.length,
    artifacts: artifacts.map(({ name, id, size, sha256 }) => ({
      name, id, expired: false, size_in_bytes: size, digest: 'sha256:' + sha256,
      workflow_run: {
        id: 12345678901, repository_id: 1494130157, head_repository_id: 1494130157,
        head_sha: env.GITHUB_SHA, head_branch: 'development',
      },
    })).reverse(),
  };
}

test('the CLI signs the exact bytes for every package and links the same ZIPs', t => {
  const dir = mkdtempSync(join(tmpdir(), 'bodo-dev-sign-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const path = file => join(dir, file);
  mkdirSync(path('scripts'));
  mkdirSync(path('crates/slint-app/src/updates'), { recursive: true });
  copyFileSync(new URL('./sign-dev.mjs', import.meta.url), path('scripts/sign-dev.mjs'));
  writeFileSync(path('crates/slint-app/src/updates/dev-public.der'), pin);
  writeFileSync(path('artifacts.json'), JSON.stringify(fixture()));
  const run = (command, context) => execFileSync(process.execPath, ['scripts/sign-dev.mjs', command], {
    cwd: dir, env: { ...context, RUNNER_TEMP: dir, GITHUB_STEP_SUMMARY: path('summary.md') },
  });
  run('summary', { ...env, GITHUB_EVENT_NAME: 'workflow_dispatch', DEV_UPDATE_SIGNING_KEY: '' });
  assert.equal(existsSync(path('dev-update.json')), false);
  const summary = readFileSync(path('summary.md'), 'utf8');
  for (const item of artifacts) {
    assert.ok(summary.includes(`/actions/runs/12345678901/artifacts/${item.id}) | \`${item.sha256}\``));
  }
  run('sign', env);
  // Installed Dev builds cap the signed JSON at 32 KiB.
  assert.ok(readFileSync(path('dev-update.json')).length < 32 * 1024);
  const envelope = JSON.parse(readFileSync(path('dev-update.json'), 'utf8'));
  const expected = Buffer.from(JSON.stringify({
    repository: 'BodoDownload/bododownload', branch: 'development', build: 341, run: 12345678901,
    commit: env.GITHUB_SHA, artifacts,
  }));
  const signature = Buffer.from(envelope.signature, 'base64');
  assert.equal(signature.length, 64);
  assert.deepEqual(envelope, { manifest: expected.toString('base64'), signature: signature.toString('base64') });
  assert.ok(verify(null, expected, publicKey, signature));
  expected[0] ^= 1;
  assert.equal(verify(null, expected, publicKey, signature), false);
});

test('refuses other sources, invalid builds and incorrect keys', () => {
  for (const overrides of [
    { GITHUB_EVENT_NAME: 'pull_request' }, { GITHUB_EVENT_NAME: 'workflow_dispatch' },
    { GITHUB_REPOSITORY: 'fork/bododownload' }, { GITHUB_REPOSITORY_ID: '1' },
    { GITHUB_REF: 'refs/heads/main' }, { GITHUB_SHA: 'short' },
    { GITHUB_RUN_NUMBER: '0' }, { GITHUB_RUN_NUMBER: '1e2' }, { GITHUB_RUN_ID: '9007199254740992' },
    { DEV_UPDATE_SIGNING_KEY: '' }, { DEV_UPDATE_SIGNING_KEY: 'broken' },
  ]) {
    assert.throws(() => signDev(fixture(), { ...env, ...overrides }, pin));
  }
  const other = generateKeyPairSync('ed25519').publicKey.export({ format: 'der', type: 'spki' });
  assert.throws(() => signDev(fixture(), env, other), /does not match/);
  const wrongType = generateKeyPairSync('ec', { namedCurve: 'P-256' });
  const pem = wrongType.privateKey.export({ format: 'pem', type: 'pkcs8' });
  assert.throws(() => signDev(fixture(), { ...env, DEV_UPDATE_SIGNING_KEY: pem }, pin), /Expected Ed25519/);
});

test('refuses ambiguous, expired, invalid or foreign artifacts before signing', () => {
  const listing = fixture();
  assert.throws(() => signDev({ ...listing, total_count: artifacts.length + 1 }, env, pin));
  assert.throws(() => signDev({ ...listing, artifacts: listing.artifacts.slice(1) }, env, pin));
  for (const change of [
    { name: listing.artifacts[1].name }, { id: listing.artifacts[1].id }, { id: 0 },
    { expired: true }, { size_in_bytes: 0 }, { size_in_bytes: 128 * 1024 * 1024 + 1 },
    { digest: 'sha256:bad' }, { digest: [listing.artifacts[0].digest] }, { digest: null }, { workflow_run: null },
  ]) {
    const invalid = fixture();
    Object.assign(invalid.artifacts[0], change);
    assert.throws(() => signDev(invalid, env, pin), /tester artifact/);
  }
  for (const change of [
    { id: 1 }, { repository_id: 1 }, { head_repository_id: 1 },
    { head_sha: 'b'.repeat(40) }, { head_branch: 'main' },
  ]) {
    const invalid = fixture();
    Object.assign(invalid.artifacts[0].workflow_run, change);
    assert.throws(() => signDev(invalid, env, pin), /tester artifact/);
  }
});
