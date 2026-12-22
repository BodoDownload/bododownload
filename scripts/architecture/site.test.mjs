// The website describes the released app. Check the facts it repeats against their source.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { suggestedDownload } from '../../site/src/suggestion.ts';

const read = path => readFileSync(new URL('../../' + path, import.meta.url), 'utf8');
const cards = [...read('site/src/consts.ts').matchAll(/\{ os: '(\w+)', arch: '(\w+)',.*? file: '([^']+)' \}/g)]
  .map(([, os, arch, file]) => ({ os, arch, file }));

test('every released installer has a download card', () => {
  const installers = [...read('scripts/sign-release.mjs').matchAll(/installer: '([^']+)'/g)].map(match => 'BodoDownload-' + match[1]);
  assert.ok(installers.includes('BodoDownload-linux-x64.deb'));
  assert.deepEqual(cards.map(card => card.file).sort(), installers.sort());
});

test('the suggested download is a card for that system and processor', () => {
  const file = (ua, touchPoints = 0) => {
    const suggested = suggestedDownload(ua, touchPoints);
    return suggested && cards.find(card => card.os === suggested.os && card.arch === suggested.arch)?.file;
  };
  assert.equal(file('Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36'), 'BodoDownload-linux-x64.deb');
  assert.equal(file('Mozilla/5.0 (X11; Ubuntu; Linux x86_64; rv:140.0) Gecko/20100101'), 'BodoDownload-linux-x64.deb');
  assert.equal(file('Mozilla/5.0 (X11; Linux aarch64; rv:140.0) Gecko/20100101'), 'BodoDownload-linux-arm64.deb');
  assert.equal(file('Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36'), 'BodoDownload-android-arm64.apk');
  assert.equal(file('Mozilla/5.0 (Windows NT 10.0; Win64; x64)'), 'BodoDownload-windows-x64-setup.exe');
  assert.equal(file('Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)'), 'BodoDownload-macos-arm64.dmg');
  // An iPad asks for desktop pages as a Mac with a touch screen.
  assert.equal(file('Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)', 5), null);
  assert.equal(file('Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36', 5), null, 'an Android tablet that asks for desktop pages');
  assert.equal(file('Mozilla/5.0 (X11; Linux i686; rv:140.0)'), null);
  assert.match(suggestedDownload('X11; Linux x86_64', 0).label, /x64/);
});

test('the site uses the setting names people see in the app', () => {
  const app = ['settings.slint', 'settings-controls.slint'].map(file => read('crates/slint-app/ui/' + file)).join('\n');
  const site = ['pages/index.astro', 'components/Controls.astro'].map(file => read('site/src/' + file)).join('\n');
  for (const name of ['Connections per file', 'Downloads at once', 'Speed limit', 'Unlimited']) {
    assert.ok(app.includes(`"${name}"`), `${name} is not in the app`);
    assert.ok(site.includes(name), `${name} is not on the site`);
  }
  assert.ok(app.includes('heading: "DOWNLOADS"') && site.includes('Settings › Downloads'));
});

test('the privacy policy explains every Android permission', () => {
  const phrases = {
    INTERNET: 'Internet',
    ACCESS_NETWORK_STATE: 'Network state',
    WRITE_EXTERNAL_STORAGE: 'Storage',
    FOREGROUND_SERVICE: 'foreground service',
    FOREGROUND_SERVICE_DATA_SYNC: 'foreground service',
    POST_NOTIFICATIONS: 'Notifications',
    CAMERA: 'Camera',
    ACCESS_LOCAL_NETWORK: 'local network',
  };
  const manifest = read('src-tauri/gen/android/app/src/main/AndroidManifest.xml');
  const list = read('site/src/pages/privacy/index.astro').match(/<h2>Permissions on Android<\/h2>([\s\S]*?)<\/ul>/)[1];
  const permissions = [...manifest.matchAll(/<uses-permission android:name="([\w.]+)"/g)].map(match => match[1].split('.').pop());
  assert.ok(permissions.includes('INTERNET'));
  for (const permission of permissions) {
    assert.ok(phrases[permission], `Name ${permission} here and in the privacy policy`);
    assert.ok(list.includes(phrases[permission]), `The privacy policy does not explain ${permission}`);
  }
});
