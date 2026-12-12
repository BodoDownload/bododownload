export const ENABLED_KEY = 'defaultForPublicDownloads';
const HOLD_KEY = 'heldChromeDownload'; // one hold, kept by older versions
const HOLDS_KEY = 'heldChromeDownloads';
const HOLD_ALARM = 'restoreChromeDownload';
const HOST = 'com.bybodo.bododownload';
// Generous: on Windows the first start of the connector can take seconds (antivirus scans).
const PROBE_TIMEOUT = 10_000;
// Like IDM's dialog, an offer waits for the person: queued offers must not lapse to Chrome while
// they wait their turn. The app's window gives each offer the same 10 minutes.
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

function eligible(item, paused) {
  return item?.state === 'in_progress' && item.paused === paused && item.danger === 'safe'
    && !item.incognito && !item.byExtensionId && !item.error
    && publicLink(item.url) && (!item.finalUrl || publicLink(item.finalUrl));
}

function offerFor(item) {
  const offer = { action: 'offer', url: item.url };
  const fileName = item.filename?.split(/[\\/]/).at(-1);
  if (fileName && utf8.encode(fileName).length <= 220
    && !/[. ]$|\p{Cc}|[<>:"|?*\u202a-\u202e\u2066-\u2069]/u.test(fileName)
    && !/^\.bododownload-|\.crdownload$/i.test(fileName)
    && !/^(?:CON|PRN|AUX|NUL|CONIN\$|CONOUT\$|(?:COM|LPT)[1-9¹²³])\s*(?:\.|$)/i.test(fileName)) {
    offer.fileName = fileName;
  }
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
    const timer = setTimeout(() => finish('unavailable'), timeout);
    // Node (the tests) only: an unanswered offer must not keep the process alive for its 10 minutes.
    timer?.unref?.();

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

/** Adds "Download with BodoDownload" to links' right-click menu. */
export function registerLinkMenu(chrome) {
  chrome.runtime.onInstalled.addListener(() => {
    chrome.contextMenus.create({ id: LINK_MENU, title: 'Download with BodoDownload', contexts: ['link'] }, () => {
      // Chrome reports a duplicate id after an update; the existing item is fine.
      void chrome.runtime.lastError;
    });
  });

  chrome.contextMenus.onClicked.addListener(async (info, tab) => {
    if (info.menuItemId !== LINK_MENU) return;
    if (tab?.incognito || !publicLink(info.linkUrl)) {
      await flagProblem(chrome, tab);
      return;
    }
    const url = new URL(info.linkUrl);
    url.hash = '';
    const reply = await requestNative(chrome, { action: 'offer', url: url.href }, HOLD_TIMEOUT);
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
  // Every download Chrome starts is handed off on its own, like IDM: a second download while the
  // first offer is still open is offered too, never left to Chrome.
  const runs = new Map();
  let recovery;
  // Downloads Chrome keeps (handed back, or ones the extension leaves alone). While catching is on
  // and there are none, Chrome's download bubble stays hidden, so a caught download never flashes.
  const shown = new Set();
  let catching = true;
  // Holds live in storage so a worker that stops mid-offer can still give Chrome its download
  // back. Writes go one at a time: several downloads may change the record together.
  let writes = Promise.resolve();

  function syncBubble() {
    const enabled = !catching || shown.size > 0;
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
    writes = writes.then(async () => {
      const stored = await chrome.storage.local.get([HOLDS_KEY, HOLD_KEY]);
      const holds = { ...stored[HOLDS_KEY] };
      // An older version kept a single hold under its own key.
      if (stored[HOLD_KEY]) holds[stored[HOLD_KEY].id] = stored[HOLD_KEY];
      change(holds);
      await chrome.storage.local.set({ [HOLDS_KEY]: holds });
      if (stored[HOLD_KEY]) await chrome.storage.local.remove(HOLD_KEY);
      return holds;
    });
    return writes;
  }

  const saveHold = hold => updateHolds(holds => { holds[hold.id] = { ...hold, at: hold.at ?? Date.now() }; });
  async function dropHold(id) {
    const holds = await updateHolds(holds => { delete holds[id]; });
    if (!Object.keys(holds).length) await chrome.alarms.clear(HOLD_ALARM);
  }

  async function restoreHold(hold, relinquished = false) {
    if (hold.restart) {
      shown.add('restart');
      await syncBubble();
      try {
        shown.add(await chrome.downloads.download({ url: hold.restart }));
      } finally {
        shown.delete('restart');
        await syncBubble();
      }
    } else {
      const current = relinquished ? undefined : await currentItem(hold);
      if (current?.state === 'in_progress' && current.paused && current.canResume) {
        await chrome.downloads.resume(hold.id);
      }
    }
  }

  // Gives Chrome back a download that couldn't be handed off. If Chrome refuses, try again on the
  // alarm, then give up: a hold never lives on to block anything.
  async function settle(hold, relinquished = false) {
    try {
      await restoreHold(hold, relinquished);
      await dropHold(hold.id);
    } catch {
      if ((hold.tries ?? 0) >= 2) {
        await dropHold(hold.id);
      } else {
        await saveHold({ ...hold, tries: (hold.tries ?? 0) + 1 });
        await chrome.alarms.create(HOLD_ALARM, { delayInMinutes: 0.5 }).catch(() => {});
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

    // If this worker stops, the alarm wakes a new one to give Chrome the download back.
    await chrome.alarms.create(HOLD_ALARM, { when: Date.now() + HOLD_TIMEOUT + 5_000 });
    // Keep only Chrome's identifier and creation time so even a browser restart can release a stale pause.
    await saveHold(hold);
    let given = false;
    try {
      // Pause before asking, so Chrome writes nothing while the app answers.
      await chrome.downloads.pause(hold.id).catch(() => {});
      run.ownsPause = true;
      if (signal.aborted || !(await probeHost(chrome, signal))) return;
      const paused = await currentItem(hold);
      if (signal.aborted || !paused || !eligible(paused, paused.paused)) return;

      const restart = { ...hold, restart: paused.url };
      await saveHold(restart);
      run.removed = true;
      await chrome.downloads.cancel(hold.id);
      await chrome.downloads.erase({ id: hold.id }).catch(() => {});

      const reply = await requestNative(chrome, offerFor(paused), HOLD_TIMEOUT, signal);
      // Like IDM, Chrome never gets the download back unless the person chose Keep in Chrome
      // (declined) or BodoDownload could not be reached at all (unavailable). Closing the offer
      // or leaving it unanswered cancels it.
      if (reply === 'accepted' || reply === 'cancelled') {
        given = true;
        await dropHold(hold.id);
      } else {
        await settle(restart);
      }
    } finally {
      if (!run.removed && !given) {
        await showInChrome(hold.id);
        await settle(hold, run.relinquished);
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
    if (runs.has(item.id) || !item.startTime || !eligible(item, false)) {
      void showInChrome(item.id);
      return;
    }
    const run = {
      hold: { id: item.id, startTime: item.startTime },
      controller: new AbortController(),
      relinquished: false,
      removed: false,
    };
    runs.set(item.id, run);
    void (async () => {
      await recovery;
      await handOff(run);
    })().catch(() => {}).finally(() => { runs.delete(item.id); });
  });

  chrome.downloads.onChanged.addListener(change => {
    if (shown.has(change.id) && change.state && change.state.current !== 'in_progress') {
      shown.delete(change.id);
      void syncBubble();
    }
    const run = runs.get(change.id);
    // Once the extension removes Chrome's copy, its events no longer mean anything.
    if (!run || run.removed) return;
    if (run.ownsPause && change.paused?.current === false) run.relinquished = true;
    if (run.relinquished || change.error?.current || (change.state && change.state.current !== 'in_progress')
      || (change.danger && change.danger.current !== 'safe')) run.controller.abort();
  });

  chrome.storage.onChanged.addListener((changes, area) => {
    if (area === 'local' && changes[ENABLED_KEY]) {
      catching = changes[ENABLED_KEY].newValue !== false;
      if (!catching) for (const run of runs.values()) run.controller.abort();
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
    for (const item of running ?? []) if (!held[item.id]) shown.add(item.id);
    return syncBubble();
  });
  void recover();
}
