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

/** The hold the extension keeps for download id, if any. */
function held(run, id = item.id) {
  return run.saved.heldChromeDownloads?.[id];
}

function event() {
  const listeners = [];
  return {
    addListener(listener) { listeners.push(listener); },
    emit(...args) { for (const listener of listeners) listener(...args); },
  };
}

function fixture({ enabled = true, hold, legacyHold, running = false, fields, onProbe, onPause, onResume, onDownload } = {}) {
  const calls = [];
  const ui = [];
  const saved = { ...(enabled === null ? {} : { [ENABLED_KEY]: enabled }), ...(hold ? { heldChromeDownloads: { [hold.id]: hold } } : {}), ...(legacyHold ? { heldChromeDownload: legacyHold } : {}) };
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
      async search(query) {
        if (query.state) return running && current.state === query.state ? [{ ...current }] : [];
        return query.id === current.id ? [{ ...current }] : [];
      },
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
      async erase(query) { calls.push(['erase', query.id]); },
      setUiOptions(options) { ui.push(options.enabled); },
      async download(options) {
        calls.push(['download', options.url]);
        onDownload?.();
        return 99;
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
    native, calls, ui, saved, current, onChanged, alarms, chrome,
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
  assert.deepEqual(manifest.permissions, ['downloads', 'downloads.ui', 'nativeMessaging', 'storage', 'alarms', 'contextMenus']);
  assert.equal(manifest.host_permissions, undefined);
});

test('takes the download off Chrome\'s list, then offers its original URL, basename and size', async () => {
  const run = fixture();
  run.create();
  await flush();
  assert.deepEqual(run.calls, [
    ['pause', item.id], { action: 'probe' }, ['cancel', item.id], ['erase', item.id],
    { action: 'offer', url: item.url, fileName: 'release.zip', totalBytes: 998_171 },
  ]);
  // Until the app answers, recovery would start it in Chrome again.
  const { at, ...hold } = held(run);
  assert.deepEqual(hold, { id: item.id, startTime: item.startTime, restart: item.url });
  assert.ok(Date.now() - at < 1000);
  run.reply('accepted');
  await flush();
  assert.equal(run.calls.at(-1).action, 'offer');
  assert.equal(held(run), undefined);
  assert.equal(run.chrome.alarms.pending, undefined);
});

test('catches downloads by default, before the person has touched the switch', async () => {
  const run = fixture({ enabled: null });
  run.create();
  await flush();
  assert.deepEqual(run.calls.slice(0, 2), [['pause', item.id], { action: 'probe' }]);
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

test('lets Chrome continue when the app is missing or the download already finished', async () => {
  const missing = fixture();
  missing.native.probeResult = 'unavailable';
  missing.create();
  await flush();
  assert.deepEqual(missing.calls, [['pause', item.id], { action: 'probe' }, ['resume', item.id]]);
  assert.equal(held(missing), undefined);

  const fast = fixture({ onProbe(current) { current.state = 'complete'; } });
  fast.create();
  await flush();
  assert.deepEqual(fast.calls, [['pause', item.id], { action: 'probe' }]);
});

test('rechecks eligibility before removing and omits misleading metadata', async () => {
  const flagged = fixture({ onPause(current) { current.danger = 'asyncScanning'; } });
  flagged.create();
  await flush();
  assert.deepEqual(flagged.calls, [['pause', item.id], { action: 'probe' }, ['resume', item.id]]);

  const unknown = fixture({ fields: { filename: '/tmp/draft.crdownload', totalBytes: -1 } });
  unknown.create();
  await flush();
  assert.deepEqual(unknown.calls.at(-1), { action: 'offer', url: item.url });
  unknown.reply('declined');
  await flush();
});

test('starts it in Chrome again when the app declines, is missing, gives a bad reply, a bad reply, disconnect or disabling', async () => {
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
    assert.deepEqual(run.calls.at(-1), ['download', item.url]);
    assert.equal(run.calls.filter(call => call[0] === 'download').length, 1);
    assert.equal(held(run), undefined);
  }
});

test('cancels it, never giving it to Chrome, when the offer is closed or left unanswered', async () => {
  const run = fixture();
  run.create();
  await flush();
  run.reply('cancelled');
  await flush();
  assert.equal(run.calls.at(-1).action, 'offer');
  assert.equal(run.calls.filter(call => call[0] === 'download' || call[0] === 'resume').length, 0);
  assert.equal(held(run), undefined);
});

test('starts it in Chrome again when the app itself never answers', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const run = fixture();
  run.create();
  await flush();
  t.mock.timers.tick(10 * 60_000 + 14_999);
  await flush();
  assert.equal(run.calls.at(-1).action, 'offer');
  t.mock.timers.tick(1);
  await flush();
  assert.deepEqual(run.calls.at(-1), ['download', item.url]);
});

test('leaves a download to Chrome when the person resumes it while the app is asked', async () => {
  const run = fixture({
    onProbe(current, onChanged) {
      current.paused = false;
      onChanged.emit({ id: current.id, paused: { current: false } });
    },
  });
  run.create();
  await flush();
  assert.deepEqual(run.calls, [['pause', item.id], { action: 'probe' }]);
  assert.equal(held(run), undefined);
});

test('recovers a stale pause or removal and leaves a mismatched download alone', async () => {
  const fields = { paused: true, canResume: true };
  const restored = fixture({ fields, hold: { id: item.id, startTime: item.startTime } });
  const removed = fixture({ hold: { id: item.id, startTime: item.startTime, restart: item.url, at: Date.now() } });
  const mismatch = fixture({ fields, hold: { id: item.id, startTime: 'another time' } });
  await flush();
  assert.deepEqual(restored.calls, [['resume', item.id]]);
  assert.deepEqual(removed.calls, [['download', item.url]]);
  assert.deepEqual(mismatch.calls, []);
  for (const run of [restored, removed, mismatch]) assert.equal(held(run), undefined);
});

test('retries giving the download back to Chrome after a transient error', async () => {
  let attempts = 0;
  const run = fixture({ onDownload() { if (++attempts === 1) throw Error('temporary Chrome error'); } });
  run.create();
  await flush();
  run.reply('declined');
  await flush();
  assert.equal(held(run).tries, 1);
  run.alarms.emit({ name: 'restoreChromeDownload' });
  await flush();
  assert.equal(attempts, 2);
  assert.equal(held(run), undefined);
});

test('a hold left by a stopped worker never keeps new downloads in Chrome', async () => {
  // Kept by an older version under its single key, and Chrome refuses to start it again.
  const stale = { id: 4242, startTime: '2026-12-12T20:00:00.000Z', restart: 'https://example.com/old.zip' };
  const run = fixture({ legacyHold: stale, onDownload() { throw new Error('refused'); } });
  await flush();
  run.create();
  await flush();
  await flush();
  assert.deepEqual(run.calls.at(-1), { action: 'offer', url: item.url, fileName: 'release.zip', totalBytes: 998_171 });
  assert.deepEqual(run.calls.filter(Array.isArray).slice(-3), [['pause', item.id], ['cancel', item.id], ['erase', item.id]]);
  assert.equal(run.saved.heldChromeDownload, undefined);
  assert.equal(held(run).restart, item.url);
});

test('drops a leftover too old to start again instead of surprising the person in Chrome', async () => {
  const old = { id: 4242, startTime: '2026-12-12T20:00:00.000Z', restart: 'https://example.com/old.zip', at: Date.now() - 60 * 60_000 };
  const run = fixture({ hold: old });
  await flush();
  await flush();
  assert.deepEqual(run.calls, []);
  assert.equal(held(run, 4242), undefined);
});

test('shows downloads Chrome keeps: other extensions\' and ones still running after a worker restart', async () => {
  const run = fixture({ running: true, fields: { byExtensionId: 'otherextension' } });
  await flush();
  // The fixture's download is already running when the worker starts.
  assert.equal(run.ui.at(-1), true);
  run.create();
  await flush();
  assert.deepEqual(run.calls, []);
  assert.equal(run.ui.at(-1), true);
});

test('offers a second download while the first offer is still open', async () => {
  const run = fixture();
  run.create();
  await flush();
  const first = run.native.offer;
  run.current.id = 13;
  run.current.state = 'in_progress';
  run.current.paused = false;
  run.create();
  await flush();
  const offers = run.calls.filter(call => call.action === 'offer');
  assert.equal(offers.length, 2);
  assert.notEqual(run.native.offer, first);
  assert.deepEqual(run.calls.filter(Array.isArray).map(([what, id]) => what + id), [
    'pause12', 'cancel12', 'erase12', 'pause13', 'cancel13', 'erase13',
  ]);
});

test('hides Chrome\'s bubble while catching and shows it for downloads Chrome keeps', async () => {
  const run = fixture();
  await flush();
  assert.deepEqual(run.ui, [false]);
  run.create();
  await flush();
  run.reply('declined');
  await flush();
  // Handed back to Chrome: the bubble shows for the restarted download until it ends.
  assert.equal(run.ui.at(-1), true);
  run.onChanged.emit({ id: 99, state: { current: 'complete' } });
  await flush();
  assert.equal(run.ui.at(-1), false);

  const off = fixture({ enabled: false });
  await flush();
  assert.deepEqual(off.ui, [true]);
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
