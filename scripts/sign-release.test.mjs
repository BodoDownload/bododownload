import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

const cli = ['cli-windows-x64.zip', 'cli-macos-universal.tar.gz', 'cli-linux-arm64.tar.gz', 'cli-linux-x64.tar.gz'];

function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(), 'bododownload-signer-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const path = file => join(dir, file);
  const read = file => readFileSync(path(file), 'utf8').trim();
  const generate = name => execFileSync('pnpm', ['exec', 'tauri', 'signer', 'generate', '--ci', '--password', 'fixture', '--write-keys', path(name)]);
  generate('key');
  const env = {
    ...process.env,
    TAURI_UPDATER_PUBLIC_KEY: read('key.pub'),
    TAURI_SIGNING_PRIVATE_KEY: read('key'),
    TAURI_SIGNING_PRIVATE_KEY_PASSWORD: 'fixture',
  };
  const build = (list, min = '0.1.9') => spawnSync(process.execPath, ['scripts/sign-release.mjs', dir, 'v0.1.10', min, list], { env, encoding: 'utf8' });
  for (const name of ['windows-x64-setup.exe', 'macos-arm64.app.tar.gz', 'macos-arm64.dmg', 'android-arm64.apk', 'android.aab', 'linux-arm64.deb', 'linux-x64.deb', 'browser-extension.zip', ...cli]) {
    writeFileSync(path('bododownload-v0.1.10-' + name), 'example ' + name);
  }
  return { path, read, generate, env, build };
}

test('release signing binds desktop updates and the version policy to the app key', t => {
  const { read, build } = fixture(t);
  const result = build('windows,macos,android,linux');
  assert.equal(result.status, 0, result.stderr);
  const root = 'https://github.com/BodoDownload/bododownload/releases/download/v0.1.10/';
  const windows = 'bododownload-v0.1.10-windows-x64-setup.exe';
  const mac = 'bododownload-v0.1.10-macos-arm64.app.tar.gz';
  assert.deepEqual(JSON.parse(read('release/latest.json')), {
    version: '0.1.10',
    minimumVersion: '0.1.9',
    platforms: {
      'windows-x86_64': { url: root + windows, signature: read('release/' + windows + '.sig') },
      'darwin-aarch64': { url: root + mac, signature: read('release/' + mac + '.sig') },
      'android-aarch64': { url: root + 'bododownload-v0.1.10-android-arm64.apk', signature: '' },
      'linux-aarch64': { url: root + 'bododownload-v0.1.10-linux-arm64.deb', signature: '' },
      'linux-x86_64': { url: root + 'bododownload-v0.1.10-linux-x64.deb', signature: '' },
    },
  });
  for (const file of ['latest.json', mac, windows, ...cli.map(name => 'bododownload-v0.1.10-' + name)]) {
    const detached = Buffer.from(read('release/' + file + '.sig'), 'base64').toString();
    assert.match(detached, /\tversion:0\.1\.10\n/);
  }
  for (const suffix of ['windows-x64-setup.exe', 'macos-arm64.dmg', 'android-arm64.apk', 'linux-arm64.deb', 'linux-x64.deb', 'browser-extension.zip', ...cli]) {
    assert.equal(read('release/BodoDownload-' + suffix), read('bododownload-v0.1.10-' + suffix));
    assert.ok(read('notes.md').includes('BodoDownload-' + suffix));
  }
});

test('an invalid version policy or mismatched key stops publication', t => {
  const { read, build, generate, path, env } = fixture(t);
  assert.match(build('windows', '0.1.11').stderr, /minimum version cannot exceed/);
  generate('wrong');
  env.TAURI_UPDATER_PUBLIC_KEY = read('wrong.pub');
  assert.match(build('windows').stderr, /does not match TAURI_UPDATER_PUBLIC_KEY/);
  assert.equal(existsSync(path('release/latest.json')), false);
});

test('the feed and release omit unselected packages', t => {
  const { read, build, path } = fixture(t);
  const result = build('linux,android', '0.0.0');
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(Object.keys(JSON.parse(read('release/latest.json')).platforms), ['linux-aarch64', 'linux-x86_64', 'android-aarch64']);
  assert.doesNotMatch(read('notes.md'), /macOS|Windows/);
  assert.equal(existsSync(path('release/BodoDownload-macos-arm64.dmg')), false);
  assert.equal(existsSync(path('release/BodoDownload-cli-macos-universal.tar.gz')), false);
  assert.equal(existsSync(path('release/bododownload-v0.1.10-cli-windows-x64.zip')), false);
  assert.equal(existsSync(path('release/BodoDownload-cli-linux-x64.tar.gz')), true);
  assert.equal(existsSync(path('release/latest.json.sig')), true);
});

test('a missing selected package stops publication', t => {
  const { build, path } = fixture(t);
  rmSync(path('bododownload-v0.1.10-android-arm64.apk'));
  assert.notEqual(build('linux,android').status, 0);
  assert.equal(existsSync(path('release/latest.json')), false);
});

test('Linux publication requires both architectures', t => {
  const { build, path } = fixture(t);
  rmSync(path('bododownload-v0.1.10-linux-x64.deb'));
  assert.notEqual(build('linux').status, 0);
  assert.equal(existsSync(path('release/latest.json')), false);
});

test('a selected desktop platform requires its CLI archive', t => {
  const { build, path } = fixture(t);
  rmSync(path('bododownload-v0.1.10-cli-linux-arm64.tar.gz'));
  assert.notEqual(build('linux').status, 0);
  assert.equal(existsSync(path('release/latest.json')), false);
});

test('the offline Store package stays separate from the direct Windows updater', t => {
  const { build, env, read, path } = fixture(t);
  env.MICROSOFT_STORE_PRODUCT_ID = 'fixture';
  const store = 'bododownload-v0.1.10-windows-x64-store-setup.exe';
  writeFileSync(path(store), 'offline package');
  const result = build('windows');
  assert.equal(result.status, 0, result.stderr);
  assert.equal(read('release/' + store), 'offline package');
  assert.equal(read('release/BodoDownload-windows-x64-setup.exe'), 'example windows-x64-setup.exe');
  assert.ok(!read('release/latest.json').includes('store-setup'));
});
