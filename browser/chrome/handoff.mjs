export const ENABLED_KEY = 'defaultForPublicDownloads';
const HOLD_KEY = 'heldChromeDownload'; // one hold, kept by older versions
const HOLDS_KEY = 'heldChromeDownloads';
const HOLD_ALARM = 'restoreChromeDownload';
const HOST = 'com.bybodo.bododownload';
// Generous: on Windows the first start of the connector can take seconds (antivirus scans).
const PROBE_TIMEOUT = 10_000;
// Chromium stops waiting for filename listeners after 15 seconds. Hand the name back before
// then: the download is paused by now, and stays paused until the person decides.
const FILENAME_WINDOW = 13_000;
// Only for downloads an older version took out of Chrome to start again later.
const HOLD_TIMEOUT = 10 * 60_000 + 15_000;
const terminalStatuses = new Set(['accepted', 'declined', 'unavailable', 'cancelled']);
const utf8 = new TextEncoder();

function publicLink(value) {
  if (typeof value !== 'string' || utf8.encode(value).length > 16 * 1024 || /\p{Cc}/u.test(value)) return false;
  try {
    const url = new URL(value);
    return (url.protocol === 'https:' || url.protocol === 'http:') && !url.username && !url.password;
  } catch {
    return false;
  }
}

// Only Chrome downloads and explicit menu clicks reach this module. Avoid
// guessing from a page URL, a query parameter or a browser's playback traffic.
const mediaTypes = new Map([
  ['video/mp4', 'mp4'], ['video/webm', 'webm'], ['video/quicktime', 'mov'],
  ['video/x-matroska', 'mkv'], ['video/x-msvideo', 'avi'], ['video/x-m4v', 'm4v'],
  ['audio/mpeg', 'mp3'], ['audio/mp4', 'm4a'], ['audio/x-m4a', 'm4a'],
  ['audio/aac', 'aac'], ['audio/ogg', 'ogg'], ['audio/opus', 'opus'],
  ['audio/flac', 'flac'], ['audio/wav', 'wav'], ['audio/x-wav', 'wav'],
  ['image/jpeg', 'jpg'], ['image/png', 'png'], ['image/gif', 'gif'],
  ['image/webp', 'webp'], ['image/avif', 'avif'], ['image/heic', 'heic'],
]);
const mediaExtensions = new Set([...mediaTypes.values(), 'jpeg', 'wmv', 'flv', 'aiff', 'heif', 'tiff', 'tif', 'bmp']);
const streamTypes = new Set([
  'application/vnd.apple.mpegurl', 'application/x-mpegurl', 'application/dash+xml',
  'audio/mpegurl', 'audio/x-mpegurl', 'video/iso.segment', 'audio/iso.segment',
]);

function mimeType(item) {
  return item.mime?.split(';', 1)[0].trim().toLowerCase();
}

function basename(url) {
  try {
    return decodeURIComponent(new URL(url).pathname.split('/').at(-1));
  } catch {
    return '';
  }
}

function streamPart(url) {
  return /\.(?:m3u8|mpd|m4s|cmfa|cmfv|ism|isml|f4m)$/i.test(basename(url));
}

function eligible(item, paused) {
  return item?.state === 'in_progress' && item.paused === paused && item.danger === 'safe'
    && !item.incognito && !item.byExtensionId && !item.error
    && publicLink(item.url) && !streamPart(item.url)
    && (!item.finalUrl || (publicLink(item.finalUrl) && !streamPart(item.finalUrl)))
    && !streamTypes.has(mimeType(item));
}

function safeName(name) {
  return name && utf8.encode(name).length <= 220
    && !/[. ]$|\p{Cc}|[\\/<>:"|?*\u202a-\u202e\u2066-\u2069]/u.test(name)
    && !/^\.bododownload-|\.crdownload$/i.test(name)
    && !/^(?:CON|PRN|AUX|NUL|CONIN\$|CONOUT\$|(?:COM|LPT)[1-9¹²³])\s*(?:\.|$)/i.test(name);
}

function mediaName(url) {
  const name = basename(url);
  const dot = name.lastIndexOf('.');
  if (dot > 0 && mediaExtensions.has(name.slice(dot + 1).toLowerCase()) && safeName(name)) return name;
}

function suggestedName(item) {
  const name = item.filename?.split(/[\\/]/).at(-1);
  if (name && !safeName(name)) return;
  // A name Chrome already chose takes precedence over the MIME hint.
  if (name?.includes('.')) return name;
  const mime = mimeType(item);
  const extension = mediaTypes.get(mime);
  if (extension) {
    const path = mediaName(item.finalUrl || item.url);
    if (!name && path && path.toLowerCase().endsWith('.' + extension)) return path;
    const suggested = (name || 'download') + '.' + extension;
    if (safeName(suggested)) return suggested;
  }
  if (!name && (!mime || mime === 'application/octet-stream')) {
    return mediaName(item.finalUrl || item.url) || mediaName(item.url);
  }
  return name || undefined;
}

// The app keeps the offer open until the person picks Download or Cancel. There's no time limit.
function offerFor(item) {
  const offer = { action: 'offer', url: item.url, captured: true, untilDecided: true };
  const fileName = suggestedName(item);
  if (fileName) offer.fileName = fileName;
  if (Number.isSafeInteger(item.totalBytes) && item.totalBytes > 0) offer.totalBytes = item.totalBytes;
  return offer;
}

function requestNative(chrome, message, timeout, signal) {
  return new Promise(resolve => {
    if (signal?.aborted) {
      resolve('unavailable');
      return;
    }
    let port;
    let done = false;
    // Offers wait for the person, however long that takes. Only a probe has a timeout.
    const timer = timeout === undefined ? undefined : setTimeout(() => finish('unavailable'), timeout);

    function finish(status) {
      if (done) return;
      done = true;
      clearTimeout(timer);
      signal?.removeEventListener('abort', abort);
      try { port?.disconnect(); } catch { /* Chrome may have already disconnected the port. */ }
      resolve(status);
    }

    function abort() {
      finish('unavailable');
    }

    try {
      port = chrome.runtime.connectNative(HOST);
      port.onDisconnect.addListener(() => {
        // Read Chrome's asynchronous native-messaging error in its event scope.
        void chrome.runtime.lastError;
        finish('unavailable');
      });
      port.onMessage.addListener(reply => {
        const status = reply?.status;
        const valid = message.action === 'probe' ? status === 'ready' : terminalStatuses.has(status);
        finish(valid ? status : 'unavailable');
      });
      signal?.addEventListener('abort', abort, { once: true });
      port.postMessage(message);
    } catch {
      finish('unavailable');
    }
  });
}

const LINK_MENU = 'bododownload-link';

/** One command for direct links and native HTML media elements. */
export function registerLinkMenu(chrome) {
  chrome.runtime.onInstalled.addListener(() => {
    const options = {
      title: 'Download with BodoDownload',
      contexts: ['link', 'audio', 'video', 'image'],
      targetUrlPatterns: ['http://*/*', 'https://*/*'],
    };
    chrome.contextMenus.create({ id: LINK_MENU, ...options }, () => {
      // An earlier installation can already own this ID with link-only contexts.
      if (chrome.runtime.lastError) {
        chrome.contextMenus.update(LINK_MENU, options, () => { void chrome.runtime.lastError; });
      }
    });
  });

  chrome.contextMenus.onClicked.addListener(async (info, tab) => {
    if (info.menuItemId !== LINK_MENU) return;
    // A linked thumbnail should still download its link, not the thumbnail.
    const media = !info.linkUrl && ['audio', 'video', 'image'].includes(info.mediaType);
    const target = media ? info.srcUrl : info.linkUrl;
    if (tab?.incognito || !publicLink(target) || (media && streamPart(target))) {
      await flagProblem(chrome, tab);
      return;
    }
    const url = new URL(target);
    url.hash = '';
    const offer = { action: 'offer', url: url.href, untilDecided: true };
    const fileName = mediaName(url);
    if (fileName) offer.fileName = fileName;
    const reply = await requestNative(chrome, offer);
    if (reply === 'unavailable') await flagProblem(chrome, tab);
  });
}

/** Marks the toolbar button so the user opens the popup and sees what's wrong. */
async function flagProblem(chrome, tab) {
  const tabId = tab?.id;
  await chrome.action.setBadgeBackgroundColor({ color: '#e5484d', tabId }).catch(() => {}); // design-lint: allow badge colour must be a literal
  await chrome.action.setBadgeText({ text: '!', tabId }).catch(() => {});
}

export async function probeHost(chrome, signal) {
  return (await requestNative(chrome, { action: 'probe' }, PROBE_TIMEOUT, signal)) === 'ready';
}

export function registerHandoff(chrome) {
  // Keep Chrome's original request until the app takes responsibility or the user cancels.
  const runs = new Map();
  let recovery;
  // The bubble setting affects the whole profile. Restore it between offers and whenever
  // another download needs it, including downloads created by a different extension.
  const shown = new Set();
  let catching = true;
  // Holds live in storage so a worker that stops mid-offer can still give Chrome its download
  // back. Writes go one at a time: several downloads may change the record together.
  let writes = Promise.resolve();

  function syncBubble() {
    const enabled = !catching || !runs.size || shown.size > 0;
    return Promise.resolve(chrome.downloads.setUiOptions?.({ enabled })).catch(() => {});
  }

  async function showInChrome(id) {
    if (id !== undefined) shown.add(id);
    await syncBubble();
  }

  async function currentItem(hold) {
    const [current] = await chrome.downloads.search({ id: hold.id });
    return current?.startTime === hold.startTime ? current : undefined;
  }

  function updateHolds(change) {
    // A failed storage operation must not poison subsequent offers.
    writes = writes.catch(() => {}).then(async () => {
      const stored = await chrome.storage.local.get([HOLDS_KEY, HOLD_KEY]);
      const holds = { ...stored[HOLDS_KEY] };
      // An older version kept a single hold under its own key.
      if (stored[HOLD_KEY]) holds[stored[HOLD_KEY].id] = stored[HOLD_KEY];
      change(holds);
      // Serialize alarm changes with the holds. Settling one offer must never clear
      // the safety alarm for a second download that's just been paused.
      const pending = Object.keys(holds).length > 0;
      if (pending && !(await chrome.alarms.get(HOLD_ALARM))) {
        await chrome.alarms.create(HOLD_ALARM, { periodInMinutes: 0.5 });
      }
      await chrome.storage.local.set({ [HOLDS_KEY]: holds });
      if (!pending) await chrome.alarms.clear(HOLD_ALARM).catch(() => {});
      if (stored[HOLD_KEY]) await chrome.storage.local.remove(HOLD_KEY);
      return holds;
    });
    return writes;
  }

  const saveHold = hold => updateHolds(holds => { holds[hold.id] = { ...hold, at: hold.at ?? Date.now() }; });
  const dropHold = id => updateHolds(holds => { delete holds[id]; });

  async function finishHold(hold, relinquished = false) {
    if (hold.restart) {
      // Migration only. Older releases already removed these downloads from Chrome.
      shown.add('restart');
      await syncBubble();
      try {
        shown.add(await chrome.downloads.download({ url: hold.restart }));
      } finally {
        shown.delete('restart');
        await syncBubble();
      }
      return;
    }
    if (relinquished) return;
    const current = await currentItem(hold);
    if (current?.state !== 'in_progress' || !current.paused) return;
    // A person may have resumed and paused it again while storage or search was pending.
    const run = runs.get(hold.id);
    if (run?.relinquished) return;
    if (hold.discard && current.danger === 'safe' && !run?.controller.signal.aborted) {
      // Erase only a canceled stub, never a file Chrome finished or the user resumed.
      await chrome.downloads.cancel(hold.id);
      const canceled = await currentItem(hold);
      if (canceled?.state === 'interrupted') {
        await chrome.downloads.erase({ id: hold.id }).catch(() => {});
      }
    } else {
      await chrome.downloads.resume(hold.id);
    }
  }

  // Gives Chrome back a download that couldn't be handed off. If Chrome refuses, try again on the
  // alarm, then give up: a hold never lives on to block anything.
  async function settle(hold, relinquished = false) {
    try {
      await finishHold(hold, relinquished);
      await dropHold(hold.id);
    } catch {
      if ((hold.tries ?? 0) >= 2) {
        if (!hold.restart) await showInChrome(hold.id);
        await dropHold(hold.id);
      } else {
        await saveHold({ ...hold, tries: (hold.tries ?? 0) + 1 });
      }
    }
  }

  // Settles holds no running offer owns: a worker that stopped mid-offer left them.
  function recover() {
    if (!recovery) {
      recovery = (async () => {
        const holds = await updateHolds(() => {});
        for (const hold of Object.values(holds)) {
          if (runs.has(hold.id)) continue;
          // Too old to start again: the person has long moved on, and starting it now would be a
          // surprise download in Chrome. Older versions kept no time, so theirs count as old.
          if (hold.restart && !(Date.now() - (hold.at ?? 0) < HOLD_TIMEOUT + 60_000)) await dropHold(hold.id);
          else await settle(hold);
        }
      })().catch(() => {}).finally(() => { recovery = undefined; });
    }
    return recovery;
  }

  async function handOff(run) {
    const { hold, controller } = run;
    const { signal } = controller;
    const settings = await chrome.storage.local.get(ENABLED_KEY);
    // On unless the person turned it off: catching downloads is what the extension is for.
    if (settings[ENABLED_KEY] === false || signal.aborted || !eligible(await currentItem(hold), false)) {
      await showInChrome(hold.id);
      return;
    }

    // Save before pausing. Recovery needs only the download's identity, never a signed URL.
    await saveHold(hold);
    try {
      if (signal.aborted || !eligible(await currentItem(hold), false)) return;
      await chrome.downloads.pause(hold.id);
      run.ownsPause = true;
      const paused = await currentItem(hold);
      if (signal.aborted || !paused) return;
      const candidate = {
        ...paused,
        filename: run.filename || paused.filename,
        mime: paused.mime || run.mime,
      };
      if (!eligible(candidate, true)) return;

      // Sending the offer itself tests the native connection. Launch the host only once.
      const offer = offerFor(candidate);
      const reply = await requestNative(chrome, offer, undefined, signal);
      if (signal.aborted || (reply !== 'accepted' && reply !== 'cancelled')) return;
      run.committed = true;
      // A worker restarting between acknowledgement and cancel must never resume a second copy.
      const discard = { ...hold, discard: true };
      await saveHold(discard).catch(() => {});
      await settle(discard);
    } finally {
      if (!run.committed) {
        await showInChrome(hold.id);
        await settle(hold, !run.ownsPause || run.relinquished);
      }
    }
  }

  chrome.downloads.onCreated.addListener(item => {
    if (!catching) return;
    // Another extension's download, or one this extension started again in Chrome: Chrome keeps it.
    if (item.byExtensionId) {
      void showInChrome(item.id);
      return;
    }
    if (runs.has(item.id)) return;
    if (!item.startTime || !eligible(item, false)) {
      void showInChrome(item.id);
      return;
    }
    const run = {
      hold: { id: item.id, startTime: item.startTime },
      startedAt: Date.now(),
      controller: new AbortController(),
      relinquished: false,
      committed: false,
    };
    runs.set(item.id, run);
    void syncBubble();
    run.finished = handOff(run).catch(() => showInChrome(item.id)).finally(() => {
      runs.delete(item.id);
      void syncBubble();
    });
  });

  // Let Chrome decide the name and Save As location only when it keeps the download.
  // This also prevents small files from finishing before the pause completes.
  chrome.downloads.onDeterminingFilename.addListener((item, suggest) => {
    const run = runs.get(item.id);
    if (!run || item.startTime !== run.hold.startTime) {
      suggest();
      return;
    }
    run.filename = item.filename;
    run.mime = item.mime;
    // Release the name when the person decides, or before Chrome's own deadline if they're still
    // deciding. The download stays paused either way.
    let released = false;
    const release = () => { if (!released) { released = true; suggest(); } };
    const timer = setTimeout(release, Math.max(0, run.startedAt + FILENAME_WINDOW - Date.now()));
    void run.finished.finally(() => { clearTimeout(timer); release(); }).catch(() => {});
    return true;
  });

  chrome.downloads.onChanged.addListener(change => {
    if (shown.has(change.id) && change.state && change.state.current !== 'in_progress') {
      shown.delete(change.id);
      void syncBubble();
    }
    const run = runs.get(change.id);
    if (!run) return;
    if (run.ownsPause && change.paused?.current === false) run.relinquished = true;
    if (run.relinquished || change.error?.current || (change.state && change.state.current !== 'in_progress')
      || (change.danger && change.danger.current !== 'safe')) run.controller.abort();
  });

  chrome.storage.onChanged.addListener((changes, area) => {
    if (area === 'local' && changes[ENABLED_KEY]) {
      catching = changes[ENABLED_KEY].newValue !== false;
      if (!catching) {
        for (const run of runs.values()) if (!run.committed) run.controller.abort();
      }
      void syncBubble();
    }
  });

  chrome.alarms.onAlarm.addListener(alarm => {
    if (alarm.name === HOLD_ALARM) void recover();
  });

  // Chrome stops this worker when idle, and the set of downloads Chrome keeps goes with it.
  // Rebuild it, so the bubble stays visible for downloads still running in Chrome.
  void Promise.all([
    chrome.storage.local.get([ENABLED_KEY, HOLDS_KEY]),
    Promise.resolve(chrome.downloads.search({ state: 'in_progress' })).catch(() => []),
  ]).then(([settings, running]) => {
    catching = settings[ENABLED_KEY] !== false;
    const held = settings[HOLDS_KEY] ?? {};
    for (const item of running ?? []) if (!held[item.id] && !runs.has(item.id)) shown.add(item.id);
    return syncBubble();
  }).catch(() => {});
  void recover();
}
