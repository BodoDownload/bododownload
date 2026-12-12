export const ENABLED_KEY = 'defaultForPublicDownloads';
const HOLD_KEY = 'heldChromeDownload';
const HOLD_ALARM = 'restoreChromeDownload';
const HOST = 'com.bybodo.bododownload';
const PROBE_TIMEOUT = 3_000;
const HOLD_TIMEOUT = 90_000;
const terminalStatuses = new Set(['accepted', 'declined', 'unavailable']);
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
  let active;
  let recovery;
  // Downloads Chrome keeps (handed back, or ones the extension leaves alone). While catching is on
  // and there are none, Chrome's download bubble stays hidden, so a caught download never flashes.
  const shown = new Set();
  let catching = true;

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

  async function clearHold() {
    await chrome.storage.local.remove(HOLD_KEY);
    await chrome.alarms.clear(HOLD_ALARM);
  }

  /** Give the download back to Chrome: resume its paused item, or start it again once removed. */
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
    await clearHold();
  }

  function recover() {
    if (!recovery) {
      recovery = (async () => {
        const stored = await chrome.storage.local.get(HOLD_KEY);
        if (stored[HOLD_KEY]) await restoreHold(stored[HOLD_KEY]);
      })().catch(async () => {
        // Keep the marker if Chrome couldn't take the download back. Retry on a future alarm or startup.
        await chrome.alarms.create(HOLD_ALARM, { delayInMinutes: 0.5 }).catch(() => {});
      }).finally(() => { recovery = undefined; });
    }
    return recovery;
  }

  // Like IDM: Chrome stops at once and the download leaves Chrome's list before BodoDownload
  // asks. Keep in Chrome (or no answer) starts it in Chrome again; the extension skips its own.
  async function handOff(run) {
    const { hold, controller } = run;
    const { signal } = controller;
    let settings = await chrome.storage.local.get([ENABLED_KEY, HOLD_KEY]);
    if (settings[HOLD_KEY]) {
      // Only one download is handed off at a time (active), so a stored hold here was left by a
      // worker that stopped mid-offer. Settle it, and never let it keep new downloads in Chrome.
      await recover();
      if ((await chrome.storage.local.get(HOLD_KEY))[HOLD_KEY]) await clearHold();
      settings = await chrome.storage.local.get([ENABLED_KEY, HOLD_KEY]);
    }
    // On unless the person turned it off: catching downloads is what the extension is for.
    if (settings[ENABLED_KEY] === false || settings[HOLD_KEY]
      || signal.aborted || !eligible(await currentItem(hold), false)) {
      await showInChrome(hold.id);
      return;
    }

    await chrome.alarms.create(HOLD_ALARM, { when: Date.now() + HOLD_TIMEOUT });
    // Keep only Chrome's identifier and creation time so even a browser restart can release a stale pause.
    await chrome.storage.local.set({ [HOLD_KEY]: hold });
    let given = false;
    try {
      // Pause before asking, so Chrome writes nothing while the app answers.
      await chrome.downloads.pause(hold.id).catch(() => {});
      run.ownsPause = true;
      if (signal.aborted || !(await probeHost(chrome, signal))) return;
      const paused = await currentItem(hold);
      if (signal.aborted || !paused || !eligible(paused, paused.paused)) return;

      const restart = { ...hold, restart: paused.url };
      await chrome.storage.local.set({ [HOLD_KEY]: restart });
      run.removed = true;
      await chrome.downloads.cancel(hold.id);
      await chrome.downloads.erase({ id: hold.id }).catch(() => {});

      const reply = await requestNative(chrome, offerFor(paused), HOLD_TIMEOUT, signal);
      if (reply === 'accepted') {
        given = true;
        await clearHold();
      } else {
        await restoreHold(restart);
      }
    } finally {
      if (!run.removed && !given) {
        await showInChrome(hold.id);
        try {
          await restoreHold(hold, run.relinquished);
        } catch {
          await chrome.alarms.create(HOLD_ALARM, { delayInMinutes: 0.5 }).catch(() => {});
        }
      }
    }
  }

  chrome.downloads.onCreated.addListener(item => {
    if (!catching || item.byExtensionId) return;
    if (active || !item.startTime || !eligible(item, false)) {
      void showInChrome(item.id);
      return;
    }
    const run = {
      hold: { id: item.id, startTime: item.startTime },
      controller: new AbortController(),
      relinquished: false,
      removed: false,
    };
    active = run;
    void (async () => {
      await recovery;
      await handOff(run);
    })().catch(() => {}).finally(() => { active = undefined; });
  });

  chrome.downloads.onChanged.addListener(change => {
    if (shown.has(change.id) && change.state && change.state.current !== 'in_progress') {
      shown.delete(change.id);
      void syncBubble();
    }
    // Once the extension removes Chrome's copy, its events no longer mean anything.
    if (change.id !== active?.hold.id || active.removed) return;
    if (active.ownsPause && change.paused?.current === false) active.relinquished = true;
    if (active.relinquished || change.error?.current || (change.state && change.state.current !== 'in_progress')
      || (change.danger && change.danger.current !== 'safe')) active.controller.abort();
  });

  chrome.storage.onChanged.addListener((changes, area) => {
    if (area === 'local' && changes[ENABLED_KEY]) {
      catching = changes[ENABLED_KEY].newValue !== false;
      if (!catching) active?.controller.abort();
      void syncBubble();
    }
  });

  chrome.alarms.onAlarm.addListener(alarm => {
    if (alarm.name !== HOLD_ALARM) return;
    if (active) active.controller.abort();
    else void recover();
  });

  void chrome.storage.local.get(ENABLED_KEY).then(settings => {
    catching = settings[ENABLED_KEY] !== false;
    return syncBubble();
  });
  void recover();
}
