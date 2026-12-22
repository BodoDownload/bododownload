import { offerHost } from './native.mjs';
import { capturedFile, eligible, menuFile } from './offers.mjs';

export { probeHost } from './native.mjs';
export const ENABLED_KEY = 'defaultForPublicDownloads';
const HOLD_KEY = 'heldChromeDownload'; // one hold, kept by older versions
const HOLDS_KEY = 'heldChromeDownloads';
const HOLD_ALARM = 'restoreChromeDownload';
// Chromium stops waiting for filename listeners after 15 seconds. Hand the name back before
// then: the download is paused by now, and stays paused until the person decides.
const FILENAME_WINDOW = 13_000;
// Only for downloads an older version took out of Chrome to start again later.
const HOLD_TIMEOUT = 10 * 60_000 + 15_000;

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
    const file = !tab?.incognito && menuFile(info);
    if (!file) {
      await flagProblem(chrome, tab);
      return;
    }
    const reply = await offerHost(chrome, file);
    // Chrome has no download of its own to continue with.
    if (reply === 'unavailable' || reply === 'declined') await flagProblem(chrome, tab);
  });
}

/** Marks the toolbar button so the user opens the popup and sees what's wrong. */
async function flagProblem(chrome, tab) {
  const tabId = tab?.id;
  await chrome.action.setBadgeBackgroundColor({ color: '#e5484d', tabId }).catch(() => {}); // design-lint: allow badge colour must be a literal
  await chrome.action.setBadgeText({ text: '!', tabId }).catch(() => {});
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
      const reply = await offerHost(chrome, capturedFile(candidate), signal);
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
