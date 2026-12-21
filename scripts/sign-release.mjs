// Sign the verified desktop packages, then sign the exact JSON the app reads at launch.
import { execFileSync } from 'node:child_process';
import { createHash, verify } from 'node:crypto';
import { copyFileSync, mkdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const [input, tag, minimumVersion, requested] = process.argv.slice(2);
const semver = /^(0|[1-9]\d{0,3})\.(0|[1-9]\d{0,2})\.(0|[1-9]\d{0,2})$/;
const version = tag?.slice(1);
if (!input || !requested || !tag?.startsWith('v') || !semver.test(version) || !semver.test(minimumVersion)) {
  throw new Error('Usage: node scripts/sign-release.mjs <directory> vX.Y.Z <minimum version X.Y.Z> <platforms>');
}
const versionCode = value => value.split('.').reduce((code, part) => code * 1000 + Number(part), 0);
if (versionCode(minimumVersion) > versionCode(version)) {
  throw new Error('The minimum version cannot exceed the release version');
}

const { TAURI_UPDATER_PUBLIC_KEY, TAURI_SIGNING_PRIVATE_KEY } = process.env;
if (!TAURI_SIGNING_PRIVATE_KEY || !TAURI_UPDATER_PUBLIC_KEY) throw new Error('Missing updater key');

// Tauri wraps a Minisign public key or signature in base64. Verify the signed file
// with the public key compiled into the apps to catch mismatched CI keys before publishing.
function packet(encoded) {
  return Buffer.from(Buffer.from(encoded, 'base64').toString().split('\n')[1], 'base64');
}
const publicKey = packet(TAURI_UPDATER_PUBLIC_KEY);
if (publicKey.length !== 42 || publicKey.toString('ascii', 0, 2) !== 'Ed') throw new Error('Invalid updater public key');
const key = { format: 'jwk', key: { kty: 'OKP', crv: 'Ed25519', x: publicKey.subarray(10).toString('base64url') } };

function sign(file) {
  const path = join(dir, file);
  execFileSync('pnpm', ['exec', 'tauri', 'signer', 'sign', '--app-version', version, path], { stdio: ['ignore', 'ignore', 'inherit'] });
  const encoded = readFileSync(path + '.sig', 'utf8').trim();
  const signature = packet(encoded);
  const digest = createHash('blake2b512').update(readFileSync(path)).digest();
  if (signature.toString('ascii', 0, 2) !== 'ED' || !signature.subarray(2, 10).equals(publicKey.subarray(2, 10))
    || !verify(null, digest, key, signature.subarray(10))) {
    throw new Error(`Updater signature for ${file} does not match TAURI_UPDATER_PUBLIC_KEY`);
  }
  return encoded;
}

const packages = {
  windows: [{ target: 'windows-x86_64', installer: 'windows-x64-setup.exe', automatic: true, label: 'Windows 10 or 11 (x64)' }],
  macos: [{ target: 'darwin-aarch64', installer: 'macos-arm64.dmg', automatic: true, updater: 'macos-arm64.app.tar.gz', label: 'macOS (Apple silicon)' }],
  android: [{ target: 'android-aarch64', installer: 'android-arm64.apk', label: 'Android (ARM64)' }],
  linux: [
    { target: 'linux-aarch64', installer: 'linux-arm64.deb', label: 'Debian or Ubuntu (ARM64)' },
    { target: 'linux-x86_64', installer: 'linux-x64.deb', label: 'Debian or Ubuntu (x64)' },
  ],
};
// CLI downloads receive detached signatures but stay out of the desktop update feed.
const cliArchives = {
  windows: [['cli-windows-x64.zip', 'Windows CLI (x64)']],
  macos: [['cli-macos-universal.tar.gz', 'macOS CLI (Apple silicon and Intel)']],
  linux: [
    ['cli-linux-arm64.tar.gz', 'Linux CLI (ARM64)'],
    ['cli-linux-x64.tar.gz', 'Linux CLI (x64)'],
  ],
};
const platforms = {};
const dir = join(input, 'release');
const notes = ['Choose the installer or command-line archive for your device under Assets.', ''];
mkdirSync(dir);

function collect(suffix) {
  const name = `bododownload-${tag}-${suffix}`;
  const path = join(input, name);
  if (!statSync(path).size) throw new Error(`Empty release file: ${name}`);
  copyFileSync(path, join(dir, name));
  return name;
}

function publishAsset(suffix, label) {
  const file = collect(suffix);
  const alias = 'BodoDownload-' + suffix;
  copyFileSync(join(dir, file), join(dir, alias));
  notes.push('- **' + label + '** — `' + alias + '`');
  return file;
}

// Publish only explicitly selected packages. A missing or unsigned build cannot
// satisfy these names. Site links use fixed aliases and the signed feed pins a tag.
for (const os of new Set(requested.split(','))) {
  if (!Object.hasOwn(packages, os)) throw new Error(`Unknown platform: ${os}`);
  for (const { installer, updater, automatic, target, label } of packages[os]) {
    const file = publishAsset(installer, label);
    const payload = updater ? collect(updater) : file;
    platforms[target] = {
      url: `https://github.com/BodoDownload/bododownload/releases/download/${tag}/${payload}`,
      signature: automatic ? sign(payload) : '',
    };
  }
  for (const [archive, label] of cliArchives[os] ?? []) {
    sign(publishAsset(archive, label));
  }
  if (os === 'android') collect('android.aab');
  if (os === 'windows' && process.env.MICROSOFT_STORE_PRODUCT_ID) collect('windows-x64-store-setup.exe');
}
publishAsset('browser-extension.zip', 'Browser extension');
notes.push(
  '',
  'For Chrome, Edge, Brave, Opera, Opera GX or Vivaldi, choose **Settings → Browser extension → Show folder** in the desktop app or extract the ZIP. Enable Developer mode on your browser’s extensions page, choose **Load unpacked** and select the folder containing `manifest.json`.',
);
notes.push('', 'The app uses the signed update manifest and versioned packages.');
writeFileSync(join(input, 'notes.md'), notes.join('\n') + '\n');
writeFileSync(join(dir, 'latest.json'), JSON.stringify({ version, minimumVersion, platforms }, null, 2) + '\n');
sign('latest.json');
