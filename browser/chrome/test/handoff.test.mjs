import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { setImmediate as flush } from 'node:timers/promises';
import test from 'node:test';
import { ENABLED_KEY, probeHost, registerHandoff, registerLinkMenu } from '../handoff.mjs';

// Rust's browser host consumes the same requests and emits these replies.
const messages = JSON.parse(await readFile(new URL('native-messages.json', import.meta.url), 'utf8'));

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

function assertCaptured(offer, metadata = { fileName: 'release.zip', totalBytes: item.totalBytes }) {
  assert.deepEqual(offer, { action: 'offer', url: item.url, captured: true, untilDecided: true, ...metadata });
}

// Stall a specific persistence step while other Chrome events are dispatched.
function delayHoldWrite(run, matches) {
  const storage = run.chrome.storage.local;
  const original = storage.set;
  const gate = Promise.withResolvers();
  let blocked = false;
  storage.set = async values => {
    if (matches(values.heldChromeDownloads)) {
      blocked = true;
      storage.set = original;
      await gate.promise;
    }
    return original(values);
  };
  return () => {
    assert.ok(blocked, 'expected a hold write to be pending');
    gate.resolve();
  };
}

function event() {
  const listeners = [];
  return {
    addListener(listener) { listeners.push(listener); },
    emit(...args) { return listeners.map(listener => listener(...args)); },
  };
}

function fixture({ enabled = true, hold, legacyHold, running = false, fields, onPause, onResume, onDownload } = {}) {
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
      assert.equal(host, messages.host);
      const port = {
        onMessage: event(),
        onDisconnect: event(),
        disconnect() { port.onDisconnect.emit(); },
        postMessage(message) {
          calls.push(message);
          if (message.action === 'offer') {
            native.offer = port;
          } else {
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
      onDeterminingFilename: event(),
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
      async get(name) { return this.pending?.name === name ? this.pending : undefined; },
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

test('the popup accepts only a ready reply to its native probe', async () => {
  const run = fixture();
  run.native.probeResult = messages.probe.reply.status;
  assert.equal(await probeHost(run.chrome), true);
  assert.deepEqual(run.calls, [messages.probe.request]);
  for (const { reply } of messages.decisions) {
    run.native.probeResult = reply.status;
    assert.equal(await probeHost(run.chrome), false);
  }
});

test('capture and menu offers use the same wire format, upgrading legacy deadlines', async () => {
  for (const { request, deadlineMs } of messages.offers) {
    const expected = { ...request };
    if (deadlineMs !== null) {
      assert.equal(request.untilDecided, undefined);
      delete expected.expiresAtMs;
      expected.untilDecided = true;
    }
    if (request.captured) {
      const run = fixture({ fields: {
        url: request.url, filename: request.fileName && '/Downloads/' + request.fileName,
        totalBytes: request.totalBytes,
      } });
      run.create();
      await flush();
      assert.deepEqual(run.calls, [['pause', item.id], expected]);
      run.reply('declined');
      await flush();
    } else {
      const { calls, clicked } = menuFixture();
      await Promise.all(clicked.emit({ menuItemId: 'bododownload-link', linkUrl: request.url + '#part' }));
      assert.deepEqual(calls, [expected]);
    }
  }
});

test('only an explicit acceptance or cancellation discards the held download', async () => {
  const unexpected = [messages.probe.reply, { status: 'unknown' }, {}, null].map(reply => ({ reply, discard: false }));
  for (const { reply, discard } of [...messages.decisions, ...unexpected]) {
    const run = fixture();
    run.create();
    await flush();
    run.native.offer.onMessage.emit(reply);
    await flush();
    assert.deepEqual(run.calls.slice(2), discard ? [['cancel', item.id], ['erase', item.id]] : [['resume', item.id]]);
    assert.equal(held(run), undefined);
  }
});

test('links rejected by the native URL policy never leave the browser', async () => {
  for (const { request, reply } of messages.rejected) {
    if (reply.status !== 'declined') continue;
    const run = fixture({ fields: { url: request.url } });
    run.create();
    await flush();
    assert.deepEqual(run.calls, []);
    const { clicked, calls } = menuFixture();
    await Promise.all(clicked.emit({ menuItemId: 'bododownload-link', linkUrl: request.url }, { id: 4 }));
    assert.deepEqual(calls, [['badge', '!', 4]]);
  }
});

test('pins the identifier used in the native host allowlist', async () => {
  const manifest = JSON.parse(await readFile(new URL('../manifest.json', import.meta.url), 'utf8'));
  const hash = createHash('sha256').update(Buffer.from(manifest.key, 'base64')).digest('hex');
  const id = [...hash.slice(0, 32)].map(digit => String.fromCharCode(97 + Number.parseInt(digit, 16))).join('');
  assert.equal(id, 'gjjjikammdocmkfdbahglcnoidlbfbbb');
  assert.deepEqual(manifest.permissions, ['downloads', 'downloads.ui', 'nativeMessaging', 'storage', 'alarms', 'contextMenus']);
  assert.equal(manifest.host_permissions, undefined);
});

test('holds the original without storing its URL until the app accepts', async () => {
  const run = fixture();
  run.create();
  await flush();
  assert.equal(run.calls.length, 2);
  assert.deepEqual(run.calls[0], ['pause', item.id]);
  assertCaptured(run.calls[1]);
  const { at, ...hold } = held(run);
  assert.deepEqual(hold, { id: item.id, startTime: item.startTime });
  assert.ok(Date.now() - at < 1000);
  run.reply('accepted');
  await flush();
  assert.deepEqual(run.calls.slice(2), [['cancel', item.id], ['erase', item.id]]);
  assert.equal(held(run), undefined);
  assert.equal(run.chrome.alarms.pending, undefined);
});

test('holds the filename decision through acceptance or fallback and always releases it once', async () => {
  for (const reply of ['accepted', 'declined', 'cancelled']) {
    const run = fixture({ fields: { filename: '' } });
    let suggestions = 0;
    run.create();
    const pending = run.chrome.downloads.onDeterminingFilename.emit({ ...item, filename: 'suggested.zip' }, () => suggestions++);
    assert.deepEqual(pending, [true], 'Chrome only waits when the listener returns true');
    await flush();
    assertCaptured(run.calls.at(-1), { fileName: 'suggested.zip', totalBytes: item.totalBytes });
    assert.equal(suggestions, 0);
    run.reply(reply);
    await flush();
    assert.equal(suggestions, 1);
    assert.deepEqual(run.calls.slice(2), reply === 'declined' ? [['resume', item.id]] : [['cancel', item.id], ['erase', item.id]]);
  }
});

test('a disabled extension leaves both the download and the filename decision to Chrome', async () => {
  const run = fixture({ enabled: false });
  await flush();
  run.create();
  const suggestions = [];
  const pending = run.chrome.downloads.onDeterminingFilename.emit(item, (...args) => suggestions.push(args));
  assert.deepEqual(pending, [undefined]);
  assert.deepEqual(suggestions, [[]]);
  await flush();
  assert.deepEqual(run.calls, []);
  assert.equal(held(run), undefined);
});

test('a filename event for a reused ID is released immediately without changing the offer', async () => {
  const run = fixture();
  run.create();
  let releases = 0;
  run.chrome.downloads.onDeterminingFilename.emit(
    { ...item, startTime: 'another time', filename: 'other.zip' }, () => releases++,
  );
  assert.equal(releases, 1);
  await flush();
  assertCaptured(run.calls.at(-1));
  run.reply('declined');
  await flush();
  assert.equal(releases, 1);
});

test('never takes a download after a failed or ineffective pause', async () => {
  for (const reject of [false, true]) {
    const run = fixture();
    run.chrome.downloads.pause = async () => { if (reject) throw new Error('too late'); };
    run.create();
    await flush();
    assert.deepEqual(run.calls, []);
    assert.equal(held(run), undefined);
    assert.equal(run.ui.at(-1), true);
  }
});

test('catches downloads by default, before the person has touched the switch', async () => {
  const run = fixture({ enabled: null });
  run.create();
  await flush();
  assert.deepEqual(run.calls[0], ['pause', item.id]);
  assert.equal(run.calls[1].action, 'offer');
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
  missing.native.connectNative = () => { throw Error('missing host'); };
  missing.create();
  await flush();
  assert.deepEqual(missing.calls, [['pause', item.id], ['resume', item.id]]);
  assert.equal(held(missing), undefined);

  const fast = fixture({ onPause(current) { current.state = 'complete'; } });
  fast.create();
  await flush();
  assert.deepEqual(fast.calls, [['pause', item.id]]);
});

test('rechecks eligibility before removing and omits misleading metadata', async () => {
  const flagged = fixture({ onPause(current) { current.danger = 'asyncScanning'; } });
  flagged.create();
  await flush();
  assert.deepEqual(flagged.calls, [['pause', item.id], ['resume', item.id]]);

  const unknown = fixture({ fields: { filename: '/tmp/draft.crdownload', totalBytes: -1 } });
  unknown.create();
  await flush();
  assertCaptured(unknown.calls.at(-1), {});
  unknown.reply('declined');
  await flush();
});

test('resumes the same ID on decline, bad reply, disconnect or disabling', async () => {
  for (const stop of [
    run => run.reply('declined'),
    run => run.reply('unavailable'),
    run => run.reply('unexpected'),
    run => run.native.offer.onDisconnect.emit(),
    run => run.disable(),
  ]) {
    const run = fixture();
    run.create();
    const suggestions = [];
    run.chrome.downloads.onDeterminingFilename.emit(item, (...args) => suggestions.push(args));
    await flush();
    stop(run);
    await flush();
    run.reply('accepted');
    await flush();
    assert.deepEqual(suggestions, [[]]);
    assert.deepEqual(run.calls.at(-1), ['resume', item.id]);
    assert.equal(run.current.paused, false);
    assert.equal(run.calls.filter(call => ['cancel', 'erase', 'download'].includes(call[0])).length, 0);
    assert.equal(held(run), undefined);
  }
});

test('honors explicit cancellation without restarting the file', async () => {
  const run = fixture();
  run.create();
  await flush();
  run.reply('cancelled');
  await flush();
  assert.deepEqual(run.calls.slice(-2), [['cancel', item.id], ['erase', item.id]]);
  assert.equal(run.calls.filter(call => call[0] === 'download' || call[0] === 'resume').length, 0);
  assert.equal(held(run), undefined);
});

test('hands the name back before Chrome’s 15 second deadline but keeps the download paused', async t => {
  const started = Date.parse(item.startTime);
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: started });
  const run = fixture();
  const suggestions = [];
  run.create();
  run.chrome.downloads.onDeterminingFilename.emit(item, () => suggestions.push(Date.now() - started));
  await flush();
  t.mock.timers.tick(12_999);
  await flush();
  assert.deepEqual(suggestions, []);
  t.mock.timers.tick(1);
  await flush();
  assert.deepEqual(suggestions, [13_000]);
  assert.equal(run.current.paused, true);
  assert.deepEqual(run.calls.filter(Array.isArray), [['pause', item.id]]);
});

test('waits as long as the person takes, then hands the download over', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: Date.parse(item.startTime) });
  const run = fixture();
  run.create();
  run.chrome.downloads.onDeterminingFilename.emit(item, () => {});
  await flush();
  t.mock.timers.tick(60 * 60_000);
  await flush();
  assert.equal(run.current.paused, true);
  assert.deepEqual(run.calls.filter(Array.isArray), [['pause', item.id]]);
  run.reply('accepted');
  await flush();
  assert.deepEqual(run.calls.filter(Array.isArray), [['pause', item.id], ['cancel', item.id], ['erase', item.id]]);
  assert.equal(held(run), undefined);
});

test('gives Chrome its download back when the person declines after a long wait', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: Date.parse(item.startTime) });
  const run = fixture();
  run.create();
  await flush();
  t.mock.timers.tick(30 * 60_000);
  run.reply('declined');
  await flush();
  assert.deepEqual(run.calls.filter(Array.isArray), [['pause', item.id], ['resume', item.id]]);
  assert.equal(held(run), undefined);
});

test('a user resume and pause during acknowledgement persistence takes priority over cancellation', async () => {
  const run = fixture();
  run.create();
  await flush();
  const release = delayHoldWrite(run, holds => holds[item.id]?.discard);
  run.reply('accepted');
  await flush();
  for (const paused of [false, true]) {
    run.current.paused = paused;
    run.onChanged.emit({ id: item.id, paused: { current: paused } });
  }
  release();
  await flush();
  run.alarms.emit({ name: 'restoreChromeDownload' });
  await flush();
  assert.deepEqual(run.calls.filter(Array.isArray), [['pause', item.id]]);
  assert.equal(run.current.paused, true);
  assert.equal(held(run), undefined);
});

test('disabling capture after acknowledgement still settles the original Chrome download', async () => {
  const run = fixture();
  run.create();
  await flush();
  const release = delayHoldWrite(run, holds => holds[item.id]?.discard);
  run.reply('accepted');
  await flush();
  run.disable();
  release();
  await flush();
  assert.deepEqual(run.calls.slice(2), [['cancel', item.id], ['erase', item.id]]);
  assert.equal(held(run), undefined);
  assert.equal(run.chrome.alarms.pending, undefined);
  assert.equal(run.ui.at(-1), true);
});

test('saving a second hold during cleanup of the first leaves its recovery alarm armed', async () => {
  const run = fixture();
  run.create();
  await flush();
  const release = delayHoldWrite(run, holds => !Object.keys(holds).length);
  run.reply('declined');
  await flush();
  assert.deepEqual(run.calls.at(-1), ['resume', item.id]);
  run.current.id = 13;
  run.create();
  await flush();
  release();
  await flush();
  assert.equal(held(run), undefined);
  assert.equal(held(run, 13).id, 13);
  assert.equal(run.current.paused, true);
  assert.equal(run.chrome.alarms.pending?.name, 'restoreChromeDownload');
  run.reply('declined');
  await flush();
  assert.deepEqual(run.calls.at(-1), ['resume', 13]);
  assert.equal(run.chrome.alarms.pending, undefined);
});

test('respects a user resume, interruption or completed file during the offer', async () => {
  for (const change of [{ paused: false }, { state: 'complete' }, { state: 'interrupted' }]) {
    const run = fixture();
    run.create();
    await flush();
    Object.assign(run.current, change);
    const key = Object.keys(change)[0];
    run.onChanged.emit({ id: item.id, [key]: { current: change[key] } });
    run.reply('accepted');
    await flush();
    assert.deepEqual(run.calls.filter(Array.isArray), [['pause', item.id]]);
    assert.equal(held(run), undefined);
  }
});

test('does not erase a different download with the same id or a finished download', async () => {
  for (const change of [{ startTime: 'another time' }, { state: 'complete' }, { paused: false }]) {
    const run = fixture();
    run.create();
    await flush();
    Object.assign(run.current, change);
    run.reply('accepted');
    await flush();
    assert.deepEqual(run.calls.filter(Array.isArray), [['pause', item.id]]);
  }
});

test('recovery completes acknowledged cancellation instead of resuming a duplicate', async () => {
  const run = fixture({ fields: { paused: true, canResume: true }, hold: { id: item.id, startTime: item.startTime, discard: true } });
  await flush();
  assert.deepEqual(run.calls, [['cancel', item.id], ['erase', item.id]]);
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
  const run = fixture({ onResume() { if (++attempts === 1) throw Error('temporary Chrome error'); } });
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
  assertCaptured(run.calls.at(-1));
  assert.deepEqual(run.calls.filter(Array.isArray).slice(-1), [['pause', item.id]]);
  assert.equal(run.saved.heldChromeDownload, undefined);
  assert.equal(held(run).restart, undefined);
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
    'pause12', 'pause13',
  ]);
});

test('hides Chrome\'s bubble while catching and shows it for downloads Chrome keeps', async () => {
  const run = fixture();
  await flush();
  assert.deepEqual(run.ui, [true]);
  run.create();
  assert.equal(run.ui.at(-1), false);
  await flush();
  run.reply('declined');
  await flush();
  // Handed back to Chrome: the original remains visible.
  assert.equal(run.ui.at(-1), true);
  run.onChanged.emit({ id: item.id, state: { current: 'complete' } });
  await flush();
  assert.equal(run.ui.at(-1), true);

  const off = fixture({ enabled: false });
  await flush();
  assert.deepEqual(off.ui, [true]);
});

function menuFixture({ reply = 'accepted', host = true, existing = false } = {}) {
  const calls = [];
  const installed = event();
  const clicked = event();
  const chrome = {
    runtime: {
      onInstalled: installed,
      lastError: undefined,
      connectNative(name) {
        assert.equal(name, messages.host);
        if (!host) throw new Error('host not registered');
        const port = {
          onMessage: event(),
          onDisconnect: event(),
          disconnect() {},
          postMessage(message) {
            calls.push(message);
            if (reply !== null) queueMicrotask(() => port.onMessage.emit({ status: reply }));
          },
        };
        return port;
      },
    },
    contextMenus: {
      onClicked: clicked,
      create(item, done) {
        calls.push(['menu', item]);
        if (existing) chrome.runtime.lastError = { message: 'duplicate id' };
        done?.();
        chrome.runtime.lastError = undefined;
      },
      update(id, options, done) { calls.push(['update', id, options]); done?.(); },
    },
    action: {
      async setBadgeText(badge) { calls.push(['badge', badge.text, badge.tabId]); },
      async setBadgeBackgroundColor() {},
    },
  };
  registerLinkMenu(chrome);
  return { calls, installed, clicked };
}

test('registers one direct link and media command and upgrades the existing link menu', () => {
  const options = {
    title: 'Download with BodoDownload',
    contexts: ['link', 'audio', 'video', 'image'],
    targetUrlPatterns: ['http://*/*', 'https://*/*'],
  };
  for (const existing of [false, true]) {
    const { calls, installed } = menuFixture({ existing });
    installed.emit({ reason: existing ? 'update' : 'install' });
    assert.deepEqual(calls[0], ['menu', { id: 'bododownload-link', ...options }]);
    assert.deepEqual(calls.slice(1), existing ? [['update', 'bododownload-link', options]] : []);
  }
});

test('offers a right-clicked link without its fragment', async () => {
  const { calls, clicked } = menuFixture();
  clicked.emit({ menuItemId: 'bododownload-link', linkUrl: 'https://example.com/file.zip#part' }, { id: 4, incognito: false });
  await flush();
  assert.deepEqual(calls, [{ action: 'offer', url: 'https://example.com/file.zip', untilDecided: true }]);
});

test('right-click offers have no time limit either', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const { calls, clicked } = menuFixture({ reply: null });
  clicked.emit({ menuItemId: 'bododownload-link', linkUrl: item.url }, { id: 4 });
  t.mock.timers.tick(24 * 60 * 60_000);
  await flush();
  assert.deepEqual(calls, [{ action: 'offer', url: item.url, untilDecided: true }]);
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

test('flags the button only when the app gives a link back', async () => {
  for (const [reply, badges] of [['accepted', 0], ['cancelled', 0], ['declined', 1], ['unavailable', 1]]) {
    const { calls, clicked } = menuFixture({ reply });
    clicked.emit({ menuItemId: 'bododownload-link', linkUrl: item.url }, { id: 4 });
    await flush(); await flush();
    assert.equal(calls.filter(call => call[0] === 'badge').length, badges, reply);
  }
});

test('ignores other menu items', async () => {
  const { calls, clicked } = menuFixture();
  clicked.emit({ menuItemId: 'other', linkUrl: 'https://example.com/file.zip' }, { id: 4 });
  await flush();
  assert.deepEqual(calls, []);
});

test('recognizes direct media downloads from trusted Chrome fields without replacing explicit names', async () => {
  for (const [fields, fileName] of [
    [{ filename: '/Downloads/recording', mime: 'Video/MP4; codecs=avc1' }, 'recording.mp4'],
    [{ filename: '', mime: 'audio/mpeg', finalUrl: 'https://cdn.example.com/Morning%20mix.mp3?session=private' }, 'Morning mix.mp3'],
    [{ filename: '', mime: 'image/webp', finalUrl: 'https://cdn.example.com/get?filename=trust-me.exe' }, 'download.webp'],
    [{ filename: '', mime: 'application/octet-stream', finalUrl: 'https://cdn.example.com/watch.MKV' }, 'watch.MKV'],
    [{ filename: 'already.mov', mime: 'video/mp4' }, 'already.mov'],
    [{ filename: '', mime: 'text/html', finalUrl: 'https://cdn.example.com/looks-like.mp4' }, undefined],
    [{ filename: '', mime: '', finalUrl: 'https://cdn.example.com/movie?name=example.mp4' }, undefined],
    [{ filename: '', mime: '', finalUrl: 'https://cdn.example.com/%2e%2e%2fmovie.mp4' }, undefined],
    [{ filename: '', mime: '', finalUrl: 'https://cdn.example.com/%5Cmovie.mp4' }, undefined],
    [{ filename: '', mime: '', finalUrl: 'https://cdn.example.com/%E2%80%AEexe.mp4' }, undefined],
  ]) {
    const run = fixture({ fields });
    run.create();
    await flush();
    const expected = { totalBytes: item.totalBytes };
    if (fileName) expected.fileName = fileName;
    assertCaptured(run.calls.at(-1), expected);
    // Never retain a final CDN URL or its credentials in Chrome hold storage.
    assert.equal('url' in held(run), false);
    run.reply('declined');
    await flush();
    assert.deepEqual(run.calls.at(-1), ['resume', item.id]);
  }
});

test('a direct media filename hint arriving through the filename listener is used once', async () => {
  const run = fixture({ fields: { filename: '' } });
  run.create();
  let count = 0;
  run.chrome.downloads.onDeterminingFilename.emit(
    { ...item, filename: 'Field recording', mime: 'audio/flac' }, () => count++,
  );
  await flush();
  assertCaptured(run.calls.at(-1), { fileName: 'Field recording.flac', totalBytes: item.totalBytes });
  run.reply('accepted');
  await flush();
  assert.equal(count, 1);
});

test('leaves streaming manifests and segments to Chrome, including after redirects', async () => {
  for (const fields of [
    { finalUrl: 'https://cdn.example.com/playlist.m3u8?token=abc' },
    { finalUrl: 'https://cdn.example.com/segment.M4S' },
    { mime: 'application/dash+xml' },
    { mime: 'application/vnd.apple.mpegurl; charset=UTF-8' },
  ]) {
    const run = fixture({ fields });
    run.create();
    await flush();
    assert.deepEqual(run.calls, []);
    assert.equal(held(run), undefined);
  }
});

test('media commands offer only the direct source without tabs, page URLs or fragments', async () => {
  for (const [mediaType, srcUrl, fileName] of [
    ['video', 'https://cdn.example.com/First%20take.mp4?signature=abc#t=12', 'First take.mp4'],
    ['audio', 'https://cdn.example.com/show.m4a', 'show.m4a'],
    ['image', 'http://cdn.example.com/image.webp', 'image.webp'],
    ['video', 'https://cdn.example.com/get?id=4', undefined],
  ]) {
    const { calls, clicked } = menuFixture();
    clicked.emit({ menuItemId: 'bododownload-link', mediaType, srcUrl, pageUrl: 'https://example.com/watch' }, { id: 4 });
    await flush();
    const expected = { action: 'offer', url: srcUrl.split('#')[0], untilDecided: true };
    if (fileName) expected.fileName = fileName;
    assert.deepEqual(calls, [expected]);
  }
});

test('a link wrapping an image keeps its direct link instead of its thumbnail', async () => {
  const { calls, clicked } = menuFixture();
  clicked.emit({
    menuItemId: 'bododownload-link', mediaType: 'image',
    linkUrl: item.url, srcUrl: 'https://example.com/thumbnail.jpg',
  }, { id: 4 });
  await flush();
  assert.deepEqual(calls, [{ action: 'offer', url: item.url, untilDecided: true }]);
});

test('never hands off an unavailable, streaming or non-public media source', async () => {
  for (const srcUrl of [
    undefined, 'blob:https://example.com/abc', 'data:image/svg+xml,x', 'file:///movie.mp4',
    'https://user:secret@example.com/recording.mp3', 'https://example.com/video.mpd#t=1',
  ]) {
    const { calls, clicked } = menuFixture();
    clicked.emit({ menuItemId: 'bododownload-link', mediaType: 'video', srcUrl }, { id: 9 });
    await flush(); await flush();
    assert.deepEqual(calls, [['badge', '!', 9]]);
  }
});

test('a late manifest MIME hint returns the original request to Chrome', async () => {
  const run = fixture();
  run.create();
  let count = 0;
  run.chrome.downloads.onDeterminingFilename.emit({ ...item, mime: 'application/dash+xml' }, () => count++);
  await flush();
  assert.equal(count, 1);
  assert.deepEqual(run.calls, [['pause', item.id], ['resume', item.id]]);
  assert.equal(held(run), undefined);
});
