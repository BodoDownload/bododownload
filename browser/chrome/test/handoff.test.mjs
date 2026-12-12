import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { setImmediate as flush } from 'node:timers/promises';
import test from 'node:test';
import { ENABLED_KEY, registerHandoff, registerLinkMenu } from '../handoff.mjs';

const item = {
  id: 12,
  startTime: '2026-12-18T12:00:00.000Z',
  state: 'in_progress',
  paused: false,
  canResume: false,
  danger: 'safe',
  incognito: false,
  url: 'https://example.com/releases/file',
  finalUrl: 'https://media.example.com/releases/file',
  filename: 'C:\\Users\\Tony\\Downloads\\release.zip',
  totalBytes: 998_171,
};

function event() {
  const listeners = [];
  return {
    addListener(listener) { listeners.push(listener); },
    emit(...args) { for (const listener of listeners) listener(...args); },
  };
}

function fixture({ enabled = true, hold, fields, onProbe, onPause, onResume } = {}) {
  const calls = [];
  const saved = { ...(enabled === null ? {} : { [ENABLED_KEY]: enabled }), ...(hold ? { heldChromeDownload: hold } : {}) };
  const current = { ...item, ...fields };
  const onChanged = event();
  const onCreated = event();
  const settings = event();
  const alarms = event();
  const native = {
    connectNative(host) {
      assert.equal(host, 'com.bybodo.bododownload');
      const port = {
        onMessage: event(),
        onDisconnect: event(),
        disconnect() { port.onDisconnect.emit(); },
        postMessage(message) {
          calls.push(message);
          if (message.action === 'offer') {
            native.offer = port;
          } else {
            onProbe?.(current, onChanged);
            queueMicrotask(() => port.onMessage.emit({ status: native.probeResult }));
          }
        },
      };
      return port;
    },
    lastError: undefined,
    probeResult: 'ready',
  };
  const chrome = {
    runtime: native,
    downloads: {
      onCreated,
      onChanged,
      async search(query) { return query.id === current.id ? [{ ...current }] : []; },
      async pause(id) {
        calls.push(['pause', id]);
        current.paused = true;
        current.canResume = true;
        onPause?.(current, onChanged);
        onChanged.emit({ id, paused: { current: true } });
      },
      async resume(id) {
        calls.push(['resume', id]);
        onResume?.(current);
        current.paused = false;
        onChanged.emit({ id, paused: { current: false } });
      },
      async cancel(id) {
        calls.push(['cancel', id]);
        current.state = 'interrupted';
        onChanged.emit({ id, state: { current: 'interrupted' } });
      },
    },
    storage: {
      onChanged: settings,
      local: {
        async get(keys) {
          return Object.fromEntries([keys].flat().filter(key => key in saved).map(key => [key, saved[key]]));
        },
        async set(values) { Object.assign(saved, values); },
        async remove(key) { delete saved[key]; },
      },
    },
    alarms: {
      onAlarm: alarms,
      async create(name, details) { this.pending = { name, details }; },
      async clear() { delete this.pending; },
    },
  };
  registerHandoff(chrome);
  return {
    native, calls, saved, current, onChanged, alarms, chrome,
    create() { onCreated.emit({ ...current }); },
    reply(status) { native.offer.onMessage.emit({ status }); },
    disable() {
      saved[ENABLED_KEY] = false;
      settings.emit({ [ENABLED_KEY]: { newValue: false } }, 'local');
    },
  };
}

test('pins the identifier used in the native host allowlist', async () => {
  const manifest = JSON.parse(await readFile(new URL('../manifest.json', import.meta.url), 'utf8'));
  const hash = createHash('sha256').update(Buffer.from(manifest.key, 'base64')).digest('hex');
  const id = [...hash.slice(0, 32)].map(digit => String.fromCharCode(97 + Number.parseInt(digit, 16))).join('');
  assert.equal(id, 'gjjjikammdocmkfdbahglcnoidlbfbbb');
  assert.deepEqual(manifest.permissions, ['downloads', 'nativeMessaging', 'storage', 'alarms', 'contextMenus']);
  assert.equal(manifest.host_permissions, undefined);
});

test('offers a paused download with only its original URL, basename and known size', async () => {
  const run = fixture();
  run.create();
  await flush();
  assert.deepEqual(run.calls, [
    { action: 'probe' }, ['pause', item.id],
    { action: 'offer', url: item.url, fileName: 'release.zip', totalBytes: 998_171 },
  ]);
  assert.deepEqual(run.saved.heldChromeDownload, { id: item.id, startTime: item.startTime });
  run.reply('accepted');
  await flush();
  assert.deepEqual(run.calls.at(-1), ['cancel', item.id]);
  assert.equal(run.saved.heldChromeDownload, undefined);
  assert.equal(run.chrome.alarms.pending, undefined);
});

test('catches downloads by default, before the person has touched the switch', async () => {
  const run = fixture({ enabled: null });
  run.create();
  await flush();
  assert.deepEqual(run.calls.slice(0, 2), [{ action: 'probe' }, ['pause', item.id]]);
});

test('does not interfere until enabled or with nonstandard and flagged downloads', async () => {
  const candidates = [
    { enabled: false },
    { fields: { paused: true } },
    { fields: { danger: 'accepted' } },
    { fields: { danger: 'asyncScanning' } },
    { fields: { incognito: true } },
    { fields: { byExtensionId: 'anotherextension' } },
    { fields: { url: 'blob:https://example.com/fixture' } },
    { fields: { url: 'https://user:pass@example.com/fixture' } },
    { fields: { url: 'https://example.com/' + 'x'.repeat(16 * 1024) } },
    { fields: { finalUrl: 'file:///Downloads/fixture' } },
  ];
  for (const candidate of candidates) {
    const run = fixture(candidate);
    run.create();
    await flush();
    assert.deepEqual(run.calls, [], JSON.stringify(candidate));
  }
});

test('leaves fast downloads and downloads with a missing host alone', async () => {
  const missing = fixture();
  missing.native.probeResult = 'unavailable';
  missing.create();
  await flush();
  assert.deepEqual(missing.calls, [{ action: 'probe' }]);

  const fast = fixture({ onProbe(current) { current.state = 'complete'; } });
  fast.create();
  await flush();
  assert.deepEqual(fast.calls, [{ action: 'probe' }]);
});

test('rechecks eligibility after pause and omits misleading metadata', async () => {
  const flagged = fixture({ onPause(current) { current.danger = 'asyncScanning'; } });
  flagged.create();
  await flush();
  assert.deepEqual(flagged.calls, [{ action: 'probe' }, ['pause', item.id], ['resume', item.id]]);

  const unknown = fixture({ fields: { filename: '/tmp/draft.crdownload', totalBytes: -1 } });
  unknown.create();
  await flush();
  assert.deepEqual(unknown.calls.at(-1), { action: 'offer', url: item.url });
  unknown.reply('declined');
  await flush();
});

test('restores Chrome on decline, unavailable, malformed reply, disconnect or disabling', async () => {
  for (const stop of [
    run => run.reply('declined'),
    run => run.reply('unavailable'),
    run => run.reply('unexpected'),
    run => run.native.offer.onDisconnect.emit(),
    run => run.disable(),
  ]) {
    const run = fixture();
    run.create();
    await flush();
    stop(run);
    await flush();
    assert.deepEqual(run.calls.at(-1), ['resume', item.id]);
    assert.equal(run.saved.heldChromeDownload, undefined);
  }
});

test('times out after 90 seconds and restores Chrome if the native host stops responding', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const run = fixture();
  run.create();
  await flush();
  t.mock.timers.tick(89_999);
  await flush();
  assert.equal(run.calls.at(-1).action, 'offer');
  t.mock.timers.tick(1);
  await flush();
  assert.deepEqual(run.calls.at(-1), ['resume', item.id]);
});

test('does not cancel or resume a download that the user resumed and paused again', async () => {
  const run = fixture();
  run.create();
  await flush();
  run.onChanged.emit({ id: item.id, paused: { current: false } });
  run.onChanged.emit({ id: item.id, paused: { current: true } });
  run.reply('accepted');
  await flush();
  assert.equal(run.calls.at(-1).action, 'offer');
  assert.equal(run.saved.heldChromeDownload, undefined);
  assert.equal(run.current.paused, true);
});

test('will not cancel on acceptance if Chrome now considers the item unsafe', async () => {
  const run = fixture();
  run.create();
  await flush();
  run.current.danger = 'file';
  run.reply('accepted');
  await flush();
  assert.deepEqual(run.calls.at(-1), ['resume', item.id]);
});

test('recovers a stale hold and leaves a mismatched download alone', async () => {
  const fields = { paused: true, canResume: true };
  const restored = fixture({ fields, hold: { id: item.id, startTime: item.startTime } });
  const mismatch = fixture({ fields, hold: { id: item.id, startTime: 'another time' } });
  await flush();
  assert.deepEqual(restored.calls, [['resume', item.id]]);
  assert.deepEqual(mismatch.calls, []);
  assert.equal(restored.saved.heldChromeDownload, undefined);
  assert.equal(mismatch.saved.heldChromeDownload, undefined);
});

test('retries Chrome recovery after a transient resume error', async () => {
  let attempts = 0;
  const run = fixture({ onResume() { if (++attempts === 1) throw Error('temporary Chrome error'); } });
  run.create();
  await flush();
  run.reply('declined');
  await flush();
  assert.ok(run.saved.heldChromeDownload);
  run.alarms.emit({ name: 'restoreChromeDownload' });
  await flush();
  assert.equal(attempts, 2);
  assert.equal(run.saved.heldChromeDownload, undefined);
});

function menuFixture({ reply = 'accepted', host = true } = {}) {
  const calls = [];
  const installed = event();
  const clicked = event();
  const chrome = {
    runtime: {
      onInstalled: installed,
      lastError: undefined,
      connectNative(name) {
        assert.equal(name, 'com.bybodo.bododownload');
        if (!host) throw new Error('host not registered');
        const port = {
          onMessage: event(),
          onDisconnect: event(),
          disconnect() {},
          postMessage(message) { calls.push(message); queueMicrotask(() => port.onMessage.emit({ status: reply })); },
        };
        return port;
      },
    },
    contextMenus: {
      onClicked: clicked,
      create(item, done) { calls.push(['menu', item]); done?.(); },
    },
    action: {
      async setBadgeText(badge) { calls.push(['badge', badge.text, badge.tabId]); },
      async setBadgeBackgroundColor() {},
    },
  };
  registerLinkMenu(chrome);
  return { calls, installed, clicked };
}

test('adds one link menu item when installed', () => {
  const { calls, installed } = menuFixture();
  installed.emit({ reason: 'install' });
  assert.deepEqual(calls, [['menu', { id: 'bododownload-link', title: 'Download with BodoDownload', contexts: ['link'] }]]);
});

test('offers a right-clicked link without its fragment', async () => {
  const { calls, clicked } = menuFixture();
  clicked.emit({ menuItemId: 'bododownload-link', linkUrl: 'https://example.com/file.zip#part' }, { id: 4, incognito: false });
  await flush();
  assert.deepEqual(calls, [{ action: 'offer', url: 'https://example.com/file.zip' }]);
});

test('flags the button when the app is missing or the link cannot be handed off', async () => {
  for (const [info, tab, options] of [
    [{ menuItemId: 'bododownload-link', linkUrl: 'https://example.com/file.zip' }, { id: 4 }, { host: false }],
    [{ menuItemId: 'bododownload-link', linkUrl: 'https://user:pass@example.com/file.zip' }, { id: 4 }, {}],
    [{ menuItemId: 'bododownload-link', linkUrl: 'ftp://example.com/file.zip' }, { id: 4 }, {}],
    [{ menuItemId: 'bododownload-link', linkUrl: 'https://example.com/file.zip' }, { id: 4, incognito: true }, {}],
  ]) {
    const { calls, clicked } = menuFixture(options);
    clicked.emit(info, tab);
    await flush(); await flush();
    assert.deepEqual(calls.filter(call => call[0] === 'badge'), [['badge', '!', 4]], info.linkUrl);
    assert.equal(calls.some(call => call.action === 'offer'), false);
  }
});

test('ignores other menu items', async () => {
  const { calls, clicked } = menuFixture();
  clicked.emit({ menuItemId: 'other', linkUrl: 'https://example.com/file.zip' }, { id: 4 });
  await flush();
  assert.deepEqual(calls, []);
});
