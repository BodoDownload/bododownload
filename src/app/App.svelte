<script lang="ts">
  import './shell.css';
  import { DURATION } from '$lib/design/tokens';
  import '$features/downloads/downloads.css';
  import { ActionSheet, Button, Checkbox, IconButton, Menu, type MenuItem, Modal, ModalFooter, ModalText, Panel, SheetAction, Stat, Stepper, Switch, Toast } from '$lib/ui';
  import SelectionBar from '$features/downloads/SelectionBar.svelte';
  import { onMount, tick } from 'svelte';
  import { flip } from 'svelte/animate';
  import { crossfade } from 'svelte/transition';
  import { collapse, easeInOut, fade, hush, instant, motionSettled, rise, row as rowMotion } from '$lib/ui/motion';
  import { Dialog } from 'bits-ui';
  import { onBackButtonPress } from '@tauri-apps/api/app';
  import type { PluginListener } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import AddDownloadDialog from '$features/downloads/AddDownloadDialog.svelte';
  import UpdatePrompt from '$features/updates/UpdatePrompt.svelte';
  import Details from '$features/downloads/Details.svelte';
  import { inkEdge } from '$lib/brand/inkEdge';
  import Octopus from '$lib/brand/Octopus.svelte';
  import PendingRow from '$features/downloads/PendingRow.svelte';
  import ReadyTable from '$features/downloads/ReadyTable.svelte';
  import Row from '$features/downloads/Row.svelte';
  import Settings from '$features/settings/Settings.svelte';
  import Devices from '$features/devices/Devices.svelte';
  import SentRow from '$features/devices/SentRow.svelte';
  import { listDevices, loadSent, remoteDownload, saveSent, lanError, type Device, type Sent } from '$lib/api/lan';
  import SwipeRow from '$features/downloads/SwipeRow.svelte';
  import { dragSelect } from '$lib/ui/dragSelect';
  import {
    IconAlert, IconCheck, IconCircleCheck, IconClock, IconCopy, IconDots, IconDown, IconFolder,
    IconGauge, IconInfo, IconLink, IconList, IconPause, IconPlay, IconRetry, IconSave,
    IconSelectAll, IconSettings, IconStack, IconTrash, IconToFront, IconToBack, IconHold, IconLaptop,
  } from '$lib/icons';
  import {
    DEFAULT_REQUEST_LIMIT, addDownload, changeDownload, declineBrowserDownload, defaultDirectory, listDownloads, native, probeLink,
    getSettings, holdQueue, moveDownload, removeDownload, replaceDownloadLink, revealDownload, setMaxActive, setSpeedLimit, type EngineSettings, type QueueMove, runtimePlatform, runtimeSystem, saveDownloadCopy, MAX_ACTIVE, setSystemBars, takeIncomingDownload, units, waitForBrowserOfferEnd,
    type Download, type DownloadCommand, type IncomingDownload, isPhone, type RuntimePlatform,
  } from '$lib/api/downloads';
  import { bigTime, finishClock, isActive, kindOf, linkExpired, prefersReducedMotion, sectionOf, totals, type Section } from '$lib/format/flow';
  import { pausableStates, rateLabel, readError } from '$lib/format/transfer';
  import { listenForPanels, nativeQueuePreferences, returnToQueue, type NativePanel } from '$lib/api/nativeQueue';
  import { applyTheme, resolveTheme, type Appearance } from '$lib/design/theme';

  type Tab = 'all' | 'ready';
  type Pending = { key: string; url: string; error?: string };

  // ───────── Data
  let downloads = $state.raw<Download[]>([]);
  let loading = $state(true);
  let loadError = $state('');
  let platform = $state<RuntimePlatform | undefined>(native ? undefined : 'preview');
  let commandIds = $state.raw<Set<string>>(new Set());
  let pending = $state.raw<Pending[]>([]);
  let landed = $state.raw<Set<string>>(new Set());
  let history = $state.raw<number[]>([]);
  let pendingPoll = false;
  let revision = 0;
  let lastStates = new Map<string, string>();
  let defaultDir = $state('');

  // ───────── View
  let width = $state(window.innerWidth);
  let mobile = $derived(width < 840);
  let tab = $state<Tab>('all');
  let readyQuery = $state('');
  let selectedIds = $state.raw<Set<string>>(new Set());
  let anchorId = '';
  let detailsId = $state('');
  let menu = $state.raw<{ item: Download; x: number; y: number }>();
  let sheetItem = $state.raw<Download>();
  let settingsOpen = $state(false);
  let devicesPanel = $state<ReturnType<typeof Devices>>();
  let pairedDevices = $state.raw<Device[]>([]);
  let sent = $state.raw<Sent[]>(loadSent());
  let addOpen = $state(false);
  let addPrefill = $state('');
  let incomingDownload = $state.raw<IncomingDownload>();
  let deferredIncoming: IncomingDownload | undefined;
  let pendingIncoming = false;
  let cancelTargets = $state.raw<Download[]>([]);
  let cancelOpen = $state(false);
  let freshTarget = $state.raw<Download>();
  let freshOpen = $state(false);
  let freshValue = $state('');
  let freshError = $state('');
  let freshBusy = $state(false);
  let pasteValue = $state('');
  let pasteInput = $state<HTMLInputElement>();
  let addDialog = $state<ReturnType<typeof AddDownloadDialog>>();
  let updatePrompt = $state<ReturnType<typeof UpdatePrompt>>();
  let updateOpen = $state(false);
  let toast = $state.raw<{ message: string; kind: 'success' | 'error'; action?: { label: string; run: () => void } }>();
  let deleteFiles = $state(false);
  // Phone downloads live in app storage nobody else can reach, so deleting always removes the file.
  const phoneStorage = $derived(isPhone(platform));
  let engineSettings = $state.raw<EngineSettings>();
  let hidden = $state.raw<Set<string>>(new Set());
  let removal: { ids: string[]; paused: Download[]; deleteFiles: boolean; timer: ReturnType<typeof setTimeout> } | undefined;
  let toastTimer: ReturnType<typeof setTimeout> | undefined;

  // ───────── Preferences
  let themeId = $state('lime');
  let appearance = $state<Appearance>('auto');
  let connections = $state(DEFAULT_REQUEST_LIMIT);
  let systemDark = $state(matchMedia('(prefers-color-scheme: dark)').matches);
  let shownTheme = $derived(resolveTheme(themeId, appearance, systemDark));
  let prefsReady = false;
  let nativeQueue = $state<boolean>();
  let queuePanel = $state.raw<NativePanel>();
  let savedQueue = false;
  let returnAfterPanel = $state(false);

  $effect(() => {
    if (nativeQueue === undefined) return;
    const enabled = nativeQueue;
    void nativeQueuePreferences({ enabled, themeId, appearance, resolved: shownTheme.id, connections })
      .then(saved => { savedQueue = saved; }, error => {
        if (nativeQueue === enabled && savedQueue !== enabled) {
          nativeQueue = savedQueue;
          notify('Could not save the Windows queue setting.', 'error');
        }
        console.warn('Could not save Windows queue preferences', error);
      });
  });

  $effect(() => {
    const panel = queuePanel;
    if (!panel || loading || updateOpen || addOpen || freshOpen || cancelOpen) return;
    queuePanel = undefined;
    returnAfterPanel = panel.kind === 'settings' || panel.kind === 'details' || panel.kind === 'add';
    if (panel.kind === 'fullApp') return;
    settingsOpen = panel.kind === 'settings';
    detailsId = panel.kind === 'details' ? panel.value : '';
    if (panel.kind === 'ready') tab = 'ready';
    if (panel.kind === 'add') openAdd(panel.value);
    if (panel.kind === 'select') {
      tab = 'all';
      selectedIds = new Set(ordered.map(item => item.id));
    }
  });

  $effect(() => {
    if (!returnAfterPanel || settingsOpen || detailsId || updateOpen || addOpen || cancelOpen || freshOpen) return;
    returnAfterPanel = false;
    // Keep the page alive if an Undo timer or a pending transfer still needs it.
    if (removal || pending.length || commandIds.size) return;
    // Settings commits pending field edits as its controls unmount, after the panel slides out.
    void tick().then(motionSettled).then(tick).then(returnToQueue).catch(console.warn);
  });

  $effect(() => {
    applyTheme(shownTheme);
    if (platform === 'android') void setSystemBars(shownTheme.color.bg, shownTheme.mode === 'dark').catch(() => {});
  });
  $effect(() => {
    const values: [string, string, string] = [themeId, appearance, String(connections)];
    if (!prefsReady) return;
    try {
      localStorage.setItem('bododownload.themeId', values[0]);
      localStorage.setItem('bododownload.appearance', values[1]);
      localStorage.setItem('bododownload.connections', values[2]);
    } catch { /* Keep the current preferences in memory when storage is unavailable. */ }
  });

  // ───────── Derived lists
  let bySection = $derived.by(() => {
    const groups: Record<Section, Download[]> = { active: [], attention: [], paused: [], queued: [], done: [] };
    for (const item of downloads) groups[sectionOf(item.state)].push(item);
    return groups;
  });
  let completed = $derived(bySection.done.filter(item => item.state === 'completed'));
  let inProgress = $derived(downloads.length - bySection.done.length);
  // Newest first: the queue keeps the order downloads were added, not when they finished.
  let recentDone = $derived([...bySection.done].sort((a, b) => (b.completedAtMs ?? 0) - (a.completedAtMs ?? 0)).slice(0, 3));
  let stats = $derived(totals(downloads));
  // Phone header (Flow-iPhone board): pause/resume-all button, up to three stat pills, one bar per unfinished file.
  let unfinished = $derived([...bySection.active, ...bySection.attention, ...bySection.paused, ...bySection.queued]);
  let leftAll = $derived(unfinished.reduce((sum, item) => sum + Math.max(0, (item.totalBytes ?? item.bytesWritten) - item.bytesWritten), 0));
  let phonePills = $derived.by(() => {
    if (stats.active) return [
      ...(Number.isFinite(stats.seconds) ? [{ icon: IconClock, tip: 'Everything here by', text: finishClock(stats.seconds) }] : []),
      ...(stats.speed ? [{ icon: IconGauge, tip: 'Speed', text: rateLabel(stats.speed) }] : []),
      { icon: IconDown, tip: 'Still to come', text: units(stats.left) },
    ].slice(0, 3);
    if (unfinished.length) return [
      ...(leftAll ? [{ icon: IconDown, tip: 'Still to come', text: units(leftAll) }] : []),
      { icon: IconStack, tip: 'Files', text: String(unfinished.length) },
    ];
    return completed.length ? [{ icon: IconCheck, tip: 'Ready', text: String(completed.length) }] : [];
  });
  let canPauseAll = $derived(bySection.active.length + bySection.queued.length > 0);
  let canResumeAll = $derived(!canPauseAll && bySection.paused.length + bySection.attention.length > 0);
  // Bars keep the order downloads were added, so pausing or finishing one never slides the others sideways.
  let phoneBar = $derived(downloads.filter(item => sectionOf(item.state) !== 'done').map(item => ({
    id: item.id,
    grow: Math.max((item.totalBytes ?? 0) / 1e8, 8),
    done: item.totalBytes ? Math.min(1, item.bytesWritten / item.totalBytes) : 0,
    kind: kindOf(item.fileName),
    state: item.state === 'paused' ? 'paused' : sectionOf(item.state) === 'attention' ? 'failed' : 'on',
  })));
  let details = $derived(downloads.find(item => item.id === detailsId));
  let shownSections = $derived.by(() => {
    const list: { key: Section; label: string; icon: typeof IconDown; items: Download[] }[] = [
      { key: 'active', label: 'Downloading', icon: IconDown, items: bySection.active },
      { key: 'attention', label: 'Needs you', icon: IconAlert, items: bySection.attention },
      { key: 'paused', label: 'Paused', icon: IconPause, items: bySection.paused },
      { key: 'queued', label: 'Up next', icon: IconList, items: bySection.queued },
    ];
    if (tab === 'all') list.push({ key: 'done', label: 'Recently done', icon: IconCheck, items: recentDone });
    return list.filter(section => section.items.length);
  });
  let ordered = $derived(tab === 'ready' ? completed : shownSections.flatMap(section => section.items));
  let selection = $derived(downloads.filter(item => selectedIds.has(item.id)));
  let selecting = $derived(selectedIds.size > 0);
  let canPauseSel = $derived(selection.some(item => pausableStates.has(item.state)));
  let canResumeSel = $derived(selection.some(item => item.state === 'paused' || item.state === 'failed'));
  let canCancelSel = $derived(selection.length > 0);
  let allState = $derived<boolean | 'mixed'>(ordered.length && ordered.every(item => selectedIds.has(item.id)) ? true : selecting ? 'mixed' : false);

  // Width of each headline word at 1 em in Geist SemiBold (measured), so a long word can shrink to fit.
  const HEADLINE_EM: Record<string, number> = { 'Needs you': 4.63, 'All here': 3.28, 'Up next': 3.37, Paused: 3.28, Ready: 2.79, Held: 2.03 };
  const headlineEm = (value: string) => String(HEADLINE_EM[value] ?? value.length * 0.6);

  let hero = $derived.by(() => {
    if (stats.active && Number.isFinite(stats.seconds)) return { ...bigTime(stats.seconds), label: 'until everything is here' };
    if (stats.active) return { value: '…', unit: '', label: 'starting' };
    if (bySection.attention.length) return { value: 'Needs you', unit: '', label: '' };
    if (bySection.paused.length) return { value: 'Paused', unit: '', label: '' };
    if (bySection.queued.length) return { value: engineSettings?.queueHeld ? 'Held' : 'Up next', unit: '', label: '' };
    if (completed.length) return { value: 'All here', unit: '', label: '' };
    return { value: 'Ready', unit: '', label: '' };
  });

  // ───────── Motion: rows glide between sections (crossfade + flip), 280 ms ease-in-out, and section
  // groups move with them instead of jumping. Row transitions are global so a row still glides when
  // it was the last one in its section. design/README.md › Motion: switching tabs and changes to
  // more than 3 rows at once never animate, so those updates run `quiet`.
  let quiet = false;
  let placed = new Map<string, Section>();
  let placedView = '';
  $effect.pre(() => {
    const next = new Map(shownSections.flatMap(section => section.items.map(item => [item.id, section.key] as const)));
    // The first data to arrive counts as a new view too: the page fills in place, nothing glides.
    const view = `${tab} ${mobile} ${loading}`;
    let changed = view === placedView ? 0 : Infinity;
    if (placedView && view !== placedView) hush();
    for (const [id, key] of next) if (placed.get(id) !== key) changed += 1;
    for (const id of placed.keys()) if (!next.has(id)) changed += 1;
    placed = next;
    placedView = view;
    // Two frames: crossfade starts its transitions a microtask after the DOM update.
    if (changed > 3) { quiet = true; requestAnimationFrame(() => requestAnimationFrame(() => { quiet = false; })); }
  });
  const [send, receive] = crossfade({ duration: DURATION.row_move, easing: easeInOut, fallback: (node) => rowMotion(node) });
  // Quiet updates skip crossfade entirely: it measures every row, which cost 100+ ms when 500 rows
  // paused at once. With reduced motion a moving row fades out and in instead of gliding.
  const glide = (pair: typeof send) => (node: Element, params: { key: string }) =>
    quiet ? instant : prefersReducedMotion() ? rowMotion(node) : pair(node, params);
  const rowIn = glide(receive);
  const rowOut = glide(send);
  const flipTiming = () => ({ duration: quiet || prefersReducedMotion() ? 0 : DURATION.row_move, easing: easeInOut });
  // Opacity only: a leaving section is held in place by a transform that flip sets on it.
  const sectionMotion = (node: Element) => (quiet ? instant : fade(node, { duration: DURATION.row_enter }));

  // ───────── Polling and incoming links (behaviour carried over from the previous shell)
  async function refresh() {
    if (pendingPoll) return;
    const version = revision;
    pendingPoll = true;
    try {
      const snapshot = await listDownloads();
      if (version !== revision) return;
      updateDownloads(snapshot);
      loadError = '';
    } catch (error) {
      if (version === revision) loadError = readError(error);
    } finally {
      loading = false;
      pendingPoll = false;
    }
  }

  function updateDownloads(snapshot: Download[]) {
    const arrived: string[] = [];
    for (const item of snapshot) {
      const before = lastStates.get(item.id);
      if (before && before !== 'completed' && item.state === 'completed') arrived.push(item.id);
      lastStates.set(item.id, item.state);
    }
    if (arrived.length) {
      landed = new Set([...landed, ...arrived]);
      setTimeout(() => { landed = new Set([...landed].filter(id => !arrived.includes(id))); }, DURATION.finished_flash + 100);
    }
    const ids = new Set(snapshot.map(item => item.id));
    if ([...selectedIds].some(id => !ids.has(id))) selectedIds = new Set([...selectedIds].filter(id => ids.has(id)));
    downloads = hidden.size ? snapshot.filter(item => !hidden.has(item.id)) : snapshot;
    history = [...history, snapshot.filter(item => isActive(item.state)).reduce((sum, item) => sum + item.speedBps, 0)].slice(-40);
  }

  function mergeDownload(item: Download) {
    revision += 1;
    updateDownloads(downloads.some(current => current.id === item.id)
      ? downloads.map(current => current.id === item.id ? item : current)
      : [item, ...downloads]);
  }

  function overlayOpen() {
    return updateOpen || addOpen || freshOpen || settingsOpen || Boolean(detailsId && mobile) || cancelOpen || Boolean(sheetItem) || Boolean(menu);
  }

  async function checkIncoming() {
    if (!native || pendingIncoming || overlayOpen()) return;
    pendingIncoming = true;
    try {
      const draft = deferredIncoming ?? await takeIncomingDownload();
      if (!draft) return;
      if (overlayOpen()) { deferredIncoming = draft; return; }
      deferredIncoming = undefined;
      if (draft.expiresAtMs && draft.expiresAtMs <= Date.now()) return;
      incomingDownload = draft;
      addOpen = true;
    } catch (error) {
      console.warn('Could not check incoming downloads', error);
    } finally {
      pendingIncoming = false;
    }
  }

  $effect(() => {
    const draft = incomingDownload;
    if (!draft) return;
    if (!addOpen) {
      incomingDownload = undefined;
      if (draft.offerId) void declineBrowserDownload(draft.offerId).catch(console.warn);
      return;
    }
    let active = true;
    const close = () => { if (active && incomingDownload === draft) addDialog?.dismissFromBack(); };
    // Browser offers stay open until the person decides, or Chrome lets the download go.
    if (native && draft.offerId) void waitForBrowserOfferEnd(draft.offerId).then(close).catch(console.warn);
    const timer = draft.expiresAtMs ? setTimeout(close, Math.max(0, draft.expiresAtMs - Date.now())) : undefined;
    return () => { active = false; clearTimeout(timer); };
  });

  $effect(() => { if (!addOpen) addPrefill = ''; });

  // Downloads handed to another device: ask that device how they are doing until they finish.
  let polling = false;
  async function pollSent() {
    const open = sent.filter(item => !item.gone && !['completed', 'failed', 'canceled'].includes(item.last?.state ?? ''));
    if (polling || !open.length) return;
    polling = true;
    try {
      const updates = await Promise.all(open.map(async item => {
        try { return { ...item, last: await remoteDownload(item.deviceId, item.downloadId) }; }
        catch (error) { return lanError(error).code === 'not_found' ? { ...item, gone: true } : item; }
      }));
      sent = sent.map(item => updates.find(update => update.requestId === item.requestId) ?? item);
      saveSent(sent);
    } finally {
      polling = false;
    }
  }

  function sentAdded(item: Sent) {
    sent = [item, ...sent];
    saveSent(sent);
    notify(`Downloading on ${item.deviceName}.`);
  }

  function dismissSent(item: Sent) {
    sent = sent.filter(other => other.requestId !== item.requestId);
    saveSent(sent);
  }

  function closeTopLayer(): boolean {
    if (updateOpen) updatePrompt?.dismissFromBack();
    else if (freshOpen) freshOpen = false;
    else if (cancelOpen) cancelOpen = false;
    else if (addOpen) addDialog?.dismissFromBack();
    else if (sheetItem) sheetItem = undefined;
    else if (detailsId) detailsId = '';
    else if (settingsOpen && devicesPanel?.dismiss()) return true;
    else if (settingsOpen) settingsOpen = false;
    else if (selecting) clearSelection();
    else if (tab !== 'all') tab = 'all';
    else return false;
    return true;
  }

  // Android Back closes the topmost layer; at the root MainActivity sends the app to the background.
  // MainActivity also calls window.bodoBack: Tauri's own back event only reaches the first activity.
  $effect(() => {
    if (platform !== 'android') return;
    const target = window as typeof window & { bodoBack?: () => boolean };
    target.bodoBack = closeTopLayer;
    return () => { delete target.bodoBack; };
  });
  let hasBack = $derived(updateOpen || addOpen || freshOpen || settingsOpen || Boolean(detailsId) || cancelOpen || Boolean(sheetItem) || selecting || tab !== 'all');
  $effect(() => {
    if (platform !== 'android' || !hasBack) return;
    let listener: PluginListener | undefined;
    let active = true;
    const unregister = (current: PluginListener) => { void current.unregister().catch(console.warn); };
    void onBackButtonPress(() => {
      if (active) closeTopLayer();
    }).then(current => { if (active) listener = current; else unregister(current); }, console.warn);
    return () => { active = false; if (listener) unregister(listener); };
  });

  onMount(() => {
    let unlistenIncoming: (() => void) | undefined;
    let unlistenDevices: (() => void) | undefined;
    let unlistenPanels: (() => void) | undefined;
    let mounted = true;
    try {
      const storedTheme = localStorage.getItem('bododownload.themeId');
      if (storedTheme) themeId = storedTheme;
      const storedAppearance = localStorage.getItem('bododownload.appearance');
      const legacy = localStorage.getItem('bododownload.theme');
      if (storedAppearance === 'auto' || storedAppearance === 'light' || storedAppearance === 'dark') appearance = storedAppearance;
      else if (legacy === 'light' || legacy === 'dark') appearance = legacy;
      deleteFiles = localStorage.getItem('bododownload.deleteFiles') === '1';
      const storedLimit = Number(localStorage.getItem('bododownload.connections'));
      if (Number.isInteger(storedLimit) && storedLimit >= 1 && storedLimit <= 64) connections = storedLimit;
    } catch { /* Start with defaults if storage is unavailable. */ }
    prefsReady = true;
    void getSettings().then(value => { engineSettings = value; }, error => console.warn('Could not read queue settings', error));
    const media = matchMedia('(prefers-color-scheme: dark)');
    const onScheme = () => { systemDark = media.matches; };
    media.addEventListener('change', onScheme);
    if (native) {
      void runtimePlatform().then(target => { platform = target; }, error => notify(readError(error), 'error'));
      void runtimeSystem().then(os => {
        if (!mounted || os !== 'windows') return;
        void nativeQueuePreferences().then(enabled => {
          if (mounted) nativeQueue = savedQueue = enabled;
        }, console.warn);
        void listenForPanels(panel => { if (mounted) queuePanel = panel; }).then(unlisten => {
          if (mounted) unlistenPanels = unlisten; else unlisten();
        }, console.warn);
      }, console.warn);
      void listen<string>('lan-devices-changed', ({ payload }) => {
        if (devicesPanel) void devicesPanel.pairedHere(payload);
        else void listDevices().then(value => { pairedDevices = value; }, () => {});
      }).then(unlisten => {
        if (mounted) unlistenDevices = unlisten; else unlisten();
      }, console.warn);
      void listen('browser-download-offer', () => { void checkIncoming(); }).then(unlisten => {
        if (mounted) unlistenIncoming = unlisten; else unlisten();
      }, error => console.warn('Could not watch browser download offers', error));
    }
    void defaultDirectory().then(folder => { defaultDir = folder; }, () => {});
    void listDevices().then(value => { pairedDevices = value; }, () => {});
    const sentTimer = setInterval(() => { if (!document.hidden) void pollSent(); }, 2000);
    void pollSent();
    const viewport = window.visualViewport;
    function updateViewport() {
      const inset = viewport && viewport.scale === 1 ? Math.max(0, window.innerHeight - viewport.height - viewport.offsetTop) : 0;
      document.documentElement.style.setProperty('--keyboard-inset', inset + 'px');
    }
    viewport?.addEventListener('resize', updateViewport);
    updateViewport();
    function refreshWhenVisible() {
      holdToast('hidden', document.hidden);
      // Desktop receivers also refresh while their window is covered.
      if (!document.hidden || platform === 'desktop') { void refresh(); void checkIncoming(); }
    }
    refreshWhenVisible();
    const timer = setInterval(refreshWhenVisible, 1000);
    document.addEventListener('visibilitychange', refreshWhenVisible);
    return () => {
      clearInterval(sentTimer);
      mounted = false;
      unlistenIncoming?.();
      unlistenDevices?.();
      unlistenPanels?.();
      clearInterval(timer);
      clearTimeout(toastTimer);
      media.removeEventListener('change', onScheme);
      viewport?.removeEventListener('resize', updateViewport);
      document.removeEventListener('visibilitychange', refreshWhenVisible);
    };
  });

  // ───────── Actions
  function notify(message: string, kind: 'success' | 'error' = 'success', action?: { label: string; run: () => void }, ms?: number) {
    toast = { message, kind, action };
    toastLeft = ms ?? (kind === 'error' ? 6000 : 4000);
    runToast();
  }
  // The toast's time stops while a pointer or focus is on it (reaching for Undo) and while the
  // window is hidden, then resumes with what was left (Sonner's rule).
  let toastLeft = 0, toastSince = 0;
  const toastHolds = new Set<'pointer' | 'hidden'>();
  function runToast() {
    clearTimeout(toastTimer);
    if (!toast || toastHolds.size) return;
    toastSince = performance.now();
    toastTimer = setTimeout(() => { toast = undefined; }, toastLeft);
  }
  function holdToast(reason: 'pointer' | 'hidden', on: boolean) {
    if (on === toastHolds.has(reason)) return;
    if (on && !toastHolds.size && toast) { clearTimeout(toastTimer); toastLeft = Math.max(0, toastLeft - (performance.now() - toastSince)); }
    if (on) toastHolds.add(reason); else toastHolds.delete(reason);
    if (!on) { toastLeft = Math.max(toastLeft, 1500); runToast(); }
  }

  function cancellable(item: Download) {
    return !['completed', 'canceled', 'pausing', 'finalizing'].includes(item.state);
  }

  async function withBusy(id: string, work: () => Promise<void>) {
    if (commandIds.has(id)) return;
    commandIds = new Set([...commandIds, id]);
    try { await work(); }
    catch (error) { notify(readError(error), 'error'); }
    finally { const next = new Set(commandIds); next.delete(id); commandIds = next; }
  }

  function runCommand(command: DownloadCommand, item: Download, quiet = false) {
    return withBusy(item.id, async () => {
      mergeDownload(await changeDownload(command, item.id));
      if (!quiet) notify(command === 'cancel' ? 'Download canceled.' : command === 'pause' ? 'Paused.' : 'Resuming.');
    });
  }

  async function bulk(command: DownloadCommand, items: Download[]) {
    const eligible = items.filter(item => command === 'pause' ? pausableStates.has(item.state)
      : command === 'resume' ? item.state === 'paused' || item.state === 'failed' : cancellable(item));
    await Promise.all(eligible.map(item => runCommand(command, item, true)));
    if (eligible.length) {
      const noun = eligible.length === 1 ? 'download' : 'downloads';
      notify(`${command === 'pause' ? 'Paused' : command === 'resume' ? 'Resumed' : 'Canceled'} ${eligible.length} ${noun}.`);
    }
  }

  function reveal(item: Download) {
    return withBusy(item.id, async () => {
      if (phoneStorage) {
        if (await saveDownloadCopy(item.id)) notify('Copy saved.');
      } else {
        await revealDownload(item.id);
        if (!native) notify('This sample file exists only in the preview.');
      }
    });
  }

  async function copyLink(item: Download) {
    try { await navigator.clipboard.writeText(item.url); notify('Link copied.'); }
    catch { notify('Clipboard access is unavailable.', 'error'); }
  }

  // Delete, like IDM: always ask, offer to delete the files too, then allow Undo for 10 s.
  function askCancel(items: Download[]) {
    cancelTargets = items.filter(item => item.state !== 'pausing' && item.state !== 'finalizing');
    if (cancelTargets.length) cancelOpen = true;
  }

  async function confirmCancel() {
    cancelOpen = false;
    // Keep cancelTargets until the next askCancel: the dialog still shows them while it fades out.
    const targets = cancelTargets;
    clearSelection();
    if (removal) await commitRemoval();
    try { localStorage.setItem('bododownload.deleteFiles', deleteFiles ? '1' : '0'); } catch { /* The choice still applies this time. */ }
    const running = targets.filter(item => pausableStates.has(item.state));
    await Promise.all(running.map(item => runCommand('pause', item, true)));
    const ids = targets.map(item => item.id);
    hidden = new Set([...hidden, ...ids]);
    downloads = downloads.filter(item => !hidden.has(item.id));
    const noun = ids.length === 1 ? targets[0]!.fileName : `${ids.length} downloads`;
    const removeFiles = phoneStorage || deleteFiles;
    removal = { ids, paused: running, deleteFiles: removeFiles, timer: setTimeout(() => void commitRemoval(), 10000) };
    notify(`Deleted ${noun}${removeFiles && !phoneStorage ? ' and the files' : ''}.`, 'success', { label: 'Undo', run: undoRemoval }, 10000);
  }

  function undoRemoval() {
    const current = removal;
    if (!current) return;
    clearTimeout(current.timer);
    removal = undefined;
    hidden = new Set([...hidden].filter(id => !current.ids.includes(id)));
    toast = undefined;
    for (const item of current.paused) void runCommand('resume', item, true);
    void refresh();
  }

  // A download that was just paused may still be stopping: give the engine a few seconds.
  async function settled<T>(run: () => Promise<T>): Promise<T> {
    for (let attempt = 0; ; attempt++) {
      try {
        return await run();
      } catch (error) {
        if (attempt >= 40 || !/finished stopping|while it is (Pausing|Finalizing)/.test(String(error))) throw error;
        await new Promise(resolve => { setTimeout(resolve, 200); });
      }
    }
  }

  async function commitRemoval() {
    const current = removal;
    if (!current) return;
    clearTimeout(current.timer);
    removal = undefined;
    const failed: string[] = [];
    for (const id of current.ids) {
      try {
        const item = lastStates.get(id);
        if (item && !['completed', 'canceled', 'failed'].includes(item)) await settled(() => changeDownload('cancel', id));
        await settled(() => removeDownload(id, current.deleteFiles));
        lastStates.delete(id);
      } catch (error) {
        failed.push(id);
        console.warn('Could not remove download', id, error);
      }
    }
    // Removed items are gone from the next snapshot; failed ones come back.
    hidden = new Set([...hidden].filter(id => !current.ids.includes(id)));
    if (failed.length) notify(`Couldn't delete ${failed.length === 1 ? 'one download' : failed.length + ' downloads'}. It stays in the list.`, 'error');
    void refresh();
  }

  // ───────── Fresh link (keeps saved progress; the engine checks it is the same file)
  function askFreshLink(item: Download) {
    freshTarget = item;
    freshValue = '';
    freshError = '';
    freshOpen = true;
  }

  async function submitFreshLink() {
    const target = freshTarget;
    const url = validLink(freshValue);
    if (!target) return;
    if (!url) { freshError = 'Paste an HTTP or HTTPS link.'; return; }
    freshBusy = true;
    freshError = '';
    try {
      mergeDownload(await replaceDownloadLink(target.id, url.href));
      freshOpen = false;
      notify('Resuming with the new link.');
    } catch (error) {
      freshError = readError(error);
    } finally {
      freshBusy = false;
    }
  }

  // ───────── Adding
  function validLink(value: string): URL | undefined {
    try {
      const url = new URL(value.trim());
      if ((url.protocol === 'https:' || url.protocol === 'http:') && url.hostname && !url.username && !url.password) return url;
    } catch { return undefined; }
  }

  async function quickAdd(value = pasteValue, key: string = crypto.randomUUID()) {
    const url = validLink(value);
    if (!url) { notify('Paste an HTTP or HTTPS link.', 'error'); return; }
    if (!platform) return;
    pasteValue = '';
    if (mobile) pasteInput?.blur(); // drop the keyboard so the new row is visible
    tab = tab === 'ready' ? 'all' : tab;
    pending = [{ key, url: url.href }, ...pending.filter(entry => entry.key !== key)];
    try {
      // Ask the server for the name, like New download does: signed storage links end in a
      // hash, and the real name is in Content-Disposition or the redirect.
      const [directory, fileName] = await Promise.all([
        defaultDir || defaultDirectory(),
        probeLink(url.href).then(result => result.fileName, error => { console.warn('Could not read the file name', error); return undefined; }),
      ]);
      const item = await addDownload({ url: url.href, directory, connections, fileName });
      pending = pending.filter(entry => entry.key !== key);
      mergeDownload(item);
    } catch (error) {
      pending = pending.map(entry => entry.key === key ? { ...entry, error: readError(error) } : entry);
    }
  }

  function openAdd(prefill = '') {
    addPrefill = prefill || pasteValue;
    addOpen = true;
  }

  function added(item: Download) {
    mergeDownload(item);
    pasteValue = '';
    if (tab === 'ready') tab = 'all';
  }

  // ───────── Selection
  function clearSelection() { selectedIds = new Set(); anchorId = ''; }

  function toggle(item: Download, event?: MouseEvent) {
    const next = new Set(selectedIds);
    if (event?.shiftKey && anchorId) {
      const from = ordered.findIndex(entry => entry.id === anchorId);
      const to = ordered.findIndex(entry => entry.id === item.id);
      if (from >= 0 && to >= 0) {
        for (const entry of ordered.slice(Math.min(from, to), Math.max(from, to) + 1)) next.add(entry.id);
        selectedIds = next;
        return;
      }
    }
    if (next.has(item.id)) next.delete(item.id); else next.add(item.id);
    anchorId = item.id;
    selectedIds = next;
  }

  function toggleGroup(items: Download[]) {
    const all = items.every(item => selectedIds.has(item.id));
    const next = new Set(selectedIds);
    for (const item of items) { if (all) next.delete(item.id); else next.add(item.id); }
    selectedIds = next;
  }

  function selectAll() {
    selectedIds = allState === true ? new Set() : new Set(ordered.map(item => item.id));
  }

  function activate(item: Download, event: MouseEvent) {
    if (event.metaKey || event.ctrlKey || event.shiftKey || selecting) { toggle(item, event); return; }
    detailsId = item.id;
  }

  // ───────── Menus
  // Right-clicking one of several selected rows acts on the whole selection.
  function bulkMenuItems(): MenuItem[] {
    const items = selection;
    const n = items.length;
    const list: MenuItem[] = [];
    if (canPauseSel) list.push({ label: `Pause ${n} downloads`, icon: IconPause, kbd: 'Space', run: () => bulk('pause', items) });
    if (canResumeSel) list.push({ label: `Resume ${n} downloads`, icon: IconPlay, kbd: 'Space', run: () => bulk('resume', items) });
    list.push({ label: 'Clear selection', icon: IconCircleCheck, kbd: 'Esc', run: clearSelection });
    list.push('separator', { label: `Delete ${n} downloads…`, icon: IconTrash, danger: true, kbd: 'Del', run: () => askCancel(items) });
    return list;
  }

  function menuItems(item: Download): MenuItem[] {
    const list: MenuItem[] = [];
    if (pausableStates.has(item.state)) list.push({ label: 'Pause', icon: IconPause, kbd: 'Space', run: () => runCommand('pause', item) });
    if (item.state === 'paused') list.push({ label: 'Resume', icon: IconPlay, kbd: 'Space', run: () => runCommand('resume', item) });
    if (item.state === 'failed') list.push({ label: 'Retry', icon: IconRetry, run: () => runCommand('resume', item) });
    if (item.state === 'failed' || item.state === 'paused') list.push({ label: 'Use a fresh link…', icon: IconLink, run: () => askFreshLink(item) });
    if (item.state === 'completed') list.push(phoneStorage
      ? { label: 'Save to Files…', icon: IconSave, run: () => reveal(item) }
      : { label: 'Show in folder', icon: IconFolder, run: () => reveal(item) });
    if (item.state === 'queued' && bySection.queued.length > 1) {
      if (bySection.queued[0]?.id !== item.id) list.push({ label: 'Start next', icon: IconToFront, run: () => moveQueued(item, 'front') });
      if (bySection.queued.at(-1)?.id !== item.id) list.push({ label: 'Send to back', icon: IconToBack, run: () => moveQueued(item, 'back') });
    }
    list.push({ label: 'Copy link', icon: IconCopy, run: () => copyLink(item) });
    list.push({ label: 'Details', icon: IconInfo, run: () => { detailsId = item.id; } });
    list.push({ label: selectedIds.has(item.id) ? 'Deselect' : 'Select', icon: IconCircleCheck, run: () => toggle(item) });
    list.push('separator', { label: 'Delete…', icon: IconTrash, danger: true, kbd: 'Del', run: () => askCancel([item]) });
    return list;
  }

  // ───────── Queue (engine-owned): order, hold, downloads at once, speed limit
  async function applySettings(change: Promise<EngineSettings>) {
    try { engineSettings = await change; void refresh(); }
    catch (error) { notify(readError(error), 'error'); }
  }

  async function moveQueued(item: Download, to: QueueMove) {
    try {
      const order = await moveDownload(item.id, to);
      const rank = new Map(order.map((entry, at) => [entry.id, at]));
      const queued = downloads.filter(entry => rank.has(entry.id)).sort((a, b) => rank.get(a.id)! - rank.get(b.id)!);
      let next = 0;
      downloads = downloads.map(entry => rank.has(entry.id) ? queued[next++]! : entry);
    } catch (error) {
      notify(readError(error), 'error');
    }
  }

  function sheetDo(run: (target: Download) => unknown) {
    const target = sheetItem;
    sheetItem = undefined;
    if (target) run(target);
  }

  function openMenu(item: Download, event: MouseEvent) {
    if (mobile) return; // phones use long-press → action sheet
    menu = { item, x: event.clientX, y: event.clientY };
  }

  // ───────── Keyboard (Mac/desktop)
  function onKey(event: KeyboardEvent) {
    if (event.defaultPrevented || event.altKey || addOpen || cancelOpen || freshOpen || menu) return;
    const mod = event.ctrlKey || event.metaKey;
    const target = event.target as HTMLElement;
    const typing = target.matches?.('input, textarea, select') || target.isContentEditable;
    if (mod && event.key.toLowerCase() === 'n') { event.preventDefault(); openAdd(); return; }
    if (event.key === 'Escape' && (detailsId || settingsOpen)) {
      if (detailsId) detailsId = ''; else settingsOpen = false;
      return;
    }
    if (typing) return;
    if (mod && event.key.toLowerCase() === 'a') { event.preventDefault(); selectAll(); return; }
    if (mod) return;
    if (event.key === 'Escape') {
      if (detailsId) detailsId = '';
      else if (settingsOpen) settingsOpen = false;
      else if (selecting) clearSelection();
      return;
    }
    if (event.key === '/') {
      event.preventDefault();
      if (tab === 'ready') document.querySelector<HTMLInputElement>('.search input')?.focus(); else pasteInput?.focus();
      return;
    }
    if (!selecting) return;
    if (event.key === ' ') {
      event.preventDefault();
      if (canPauseSel) void bulk('pause', selection); else if (canResumeSel) void bulk('resume', selection);
    } else if (event.key === 'Backspace' || event.key === 'Delete') {
      event.preventDefault();
      askCancel(selection);
    }
  }

  function sparkPath(values: number[]) {
    if (values.length < 2) return '';
    const peak = Math.max(1, ...values) * 1.1;
    return values.map((value, index) => `${index ? 'L' : 'M'}${(index / (values.length - 1) * 120).toFixed(1)} ${(34 - value / peak * 32).toFixed(1)}`).join(' ');
  }
</script>

<svelte:window bind:innerWidth={width} onkeydown={onKey} />

<!-- ───────── Shared pieces -->
{#snippet heroBlock(size: number)}
  <div class="hero">
    <Octopus size={size} label="BodoDownload" />
    <div class="stack">
      <span class="wordmark" aria-hidden="true"><b>Bodo</b><span>Download</span></span>
      <h1 class="bignum" class:word={!hero.unit && hero.value.length > 2} style:--em={headlineEm(hero.value)} use:inkEdge={[".wordmark b", hero.value]} aria-label={hero.unit ? `${hero.value} ${hero.unit} ${hero.label}` : hero.value}>
        {hero.value}{#if hero.unit}<small>{hero.unit}</small>{/if}
      </h1>
    </div>
    {#if !mobile && history.length > 4 && Math.max(...history) > Math.min(...history) * 1.05}
      <svg class="spark" viewBox="0 0 120 36" aria-hidden="true"><path d={sparkPath(history)} fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round" /></svg>
    {/if}
    {#if stats.active || inProgress}
      <div class="facts-row">
        {#if Number.isFinite(stats.seconds) && stats.active}<Stat tip="Finishes at"><IconClock size={16} />{finishClock(stats.seconds)}</Stat>{/if}
        {#if stats.speed}<Stat tip="Speed"><IconGauge size={16} />{rateLabel(stats.speed)}</Stat>{/if}
        {#if stats.left}<Stat tip="Left to download"><IconDown size={16} />{units(stats.left)}</Stat>{/if}
      </div>
    {/if}
  </div>
{/snippet}

{#snippet phoneHero()}
  <header class="phero">
    <div class="phero-top">
      <Octopus size={72} label="BodoDownload" />
      <div class="stack">
        <span class="wordmark" aria-hidden="true"><b>Bodo</b><span>Download</span></span>
        <h1 class="bignum" class:word={!hero.unit && hero.value.length > 2} style:--em={headlineEm(hero.value)} use:inkEdge={[".wordmark b", hero.value]} aria-label={hero.unit ? `${hero.value} ${hero.unit} ${hero.label}` : hero.value}>
          {hero.value}{#if hero.unit}<small>{hero.unit}</small>{/if}
        </h1>
      </div>
      {#if canPauseAll}
        <IconButton label="Pause everything" tip={false} variant="chrome" size="lg" onclick={() => bulk('pause', bySection.active.concat(bySection.queued))}><IconPause size={20} /></IconButton>
      {:else if canResumeAll}
        <IconButton label="Resume everything" tip={false} variant="chrome" size="lg" onclick={() => bulk('resume', bySection.paused.concat(bySection.attention))}><IconPlay size={20} /></IconButton>
      {/if}
    </div>
    {#if phonePills.length}
      <div class="pills" transition:collapse|global>
        {#each phonePills as pill (pill.tip)}<span class="pill num"><pill.icon size={14} /><span class="sr-only">{pill.tip}: </span>{pill.text}</span>{/each}
      </div>
    {/if}
    {#if phoneBar.length}
      <div class="pbar" aria-hidden="true" transition:collapse|global>
        {#each phoneBar as seg (seg.id)}
          <span style:flex-grow={seg.grow}><i class={seg.state} style:--seg={`var(--k-${seg.kind})`} style:clip-path={`inset(0 ${(1 - seg.done) * 100}% 0 0)`}></i></span>
        {/each}
      </div>
    {/if}
  </header>
{/snippet}

{#snippet pasteField()}
  <form class="paste glass" novalidate onsubmit={(event) => { event.preventDefault(); void quickAdd(); }}>
    <span class="lead"><IconLink size={18} /></span>
    <input bind:this={pasteInput} bind:value={pasteValue} type="url" placeholder="Paste a link" aria-label="Download link"
      autocomplete="off" autocapitalize="none" spellcheck="false" enterkeyhint="go">
    {#if pasteValue && !mobile && defaultDir}<span class="hint">saves to {defaultDir}</span>{/if}
    <IconButton label="More download options" tip="Options" onclick={() => openAdd()}><IconDots size={18} /></IconButton>
    <IconButton label="Download" variant="accent" size="lg" type="submit" disabled={!pasteValue.trim()}><IconDown size={20} stroke={2.4} /></IconButton>
  </form>
{/snippet}

{#snippet sectionHead(section: { key: Section; label: string; icon: typeof IconDown; items: Download[] })}
  {@const all = section.items.every(item => selectedIds.has(item.id))}
  {@const some = section.items.some(item => selectedIds.has(item.id))}
  <div class="section-head" class:selecting>
    <h2 class="sh">
      <button type="button" class="sh-icon" aria-label={(all ? 'Deselect ' : 'Select ') + section.label.toLowerCase()}
        onclick={() => toggleGroup(section.items)}>
        <section.icon size={16} />
        <span class="sh-check"><Checkbox checked={all ? true : some ? 'mixed' : false} /></span>
      </button>
      {section.label} <em>{section.key === 'done' ? completed.length : section.items.length}</em>
    </h2>
    {#if section.key === 'active' && engineSettings}
      {@const max = engineSettings.maxActive}
      <Stepper class="at-once" title="At once" value={max} min={1} max={MAX_ACTIVE} onchange={(next) => applySettings(setMaxActive(next))}
        label="Downloads at once" lessLabel="Fewer downloads at once" moreLabel="More downloads at once" />
    {/if}
    {#if section.key === 'queued' && engineSettings}
      {#if engineSettings.queueHeld}<span class="held-chip"><IconHold size={13} /> Held</span>{/if}
      <IconButton label={engineSettings.queueHeld ? 'Release the queue' : 'Hold the queue'} variant="soft" style="margin-left: auto"
        onclick={() => applySettings(holdQueue(!engineSettings?.queueHeld))}>
        {#if engineSettings.queueHeld}<IconPlay size={16} />{:else}<IconHold size={16} />{/if}
      </IconButton>
    {/if}
    {#if section.key === 'done' && bySection.done.length > recentDone.length}
      <button type="button" class="more" onclick={() => (tab = 'ready')}>See all {completed.length} ›</button>
    {/if}
  </div>
{/snippet}

{#snippet rowFor(item: Download)}
  <Row {item} {platform} compact={mobile} selected={selectedIds.has(item.id)} {selecting} busy={commandIds.has(item.id)}
    landed={landed.has(item.id)} onToggle={toggle} onActivate={activate} onReveal={reveal} onMenu={openMenu} onFreshLink={askFreshLink}
    onCommand={(command, target) => runCommand(command, target)} />
{/snippet}

{#snippet list()}
  {#if loadError}
    <div class="load-error" role="alert"><IconAlert size={18} /><span>{loadError}</span><Button onclick={refresh}>Retry</Button></div>
  {/if}
  {#if sent.length && tab !== 'ready'}
    <section class="group" aria-label="On your other devices" transition:collapse|global>
      <div class="section-head"><h2 class="sh"><span class="sh-icon"><IconLaptop size={16} /></span>On your other devices <em>{sent.length}</em></h2></div>
      <div class="rows">
        {#each sent as item (item.requestId)}
          <div transition:collapse|global><SentRow {item} compact={mobile} onDismiss={() => dismissSent(item)} /></div>
        {/each}
      </div>
    </section>
  {/if}
  {#if pending.length}
    <div class="rows">
      {#each pending as entry (entry.key)}
        <PendingRow url={entry.url} error={entry.error} onRetry={() => quickAdd(entry.url, entry.key)}
          onDismiss={() => (pending = pending.filter(other => other.key !== entry.key))} />
      {/each}
    </div>
  {/if}
  {#each shownSections as section (section.key)}
    <section class="group" aria-label={section.label} transition:sectionMotion animate:flip={flipTiming()}>
      {@render sectionHead(section)}
      <div class="rows">
        {#each section.items as item (item.id)}
          <div in:rowIn|global={{ key: item.id }} out:rowOut|global={{ key: item.id }} animate:flip={flipTiming()}>
            {#if mobile}
              <SwipeRow
                lead={item.state === 'completed' ? (phoneStorage
                  ? { label: 'Save', icon: IconSave, run: () => reveal(item) }
                  : { label: 'Folder', icon: IconFolder, run: () => reveal(item) })
                  : item.state === 'queued' && bySection.queued[0]?.id !== item.id
                    ? { label: 'Next', icon: IconToFront, run: () => moveQueued(item, 'front') }
                    : { label: 'Link', icon: IconCopy, run: () => copyLink(item) }}
                trail={{ label: 'Delete', icon: IconTrash, run: () => askCancel([item]) }}
                onLongPress={() => (sheetItem = item)}>
                {@render rowFor(item)}
              </SwipeRow>
            {:else}
              {@render rowFor(item)}
            {/if}
          </div>
        {/each}
      </div>
    </section>
  {:else}
    {#if !loading && !pending.length && !(sent.length && tab !== 'ready')}
      <div class="empty" in:rowMotion>
        <Octopus size={64} variant="glyph" />
        <h2>Nothing here yet.</h2>
        <p>Paste a link above and it shows up here.</p>
      </div>
    {/if}
  {/each}
{/snippet}

{#snippet selectionBar()}
  {#if selecting}
    <SelectionBar count={selectedIds.size} {allState} onClear={clearSelection} onSelectAll={selectAll}
      onPause={canPauseSel ? () => bulk('pause', selection) : undefined}
      onResume={canResumeSel ? () => bulk('resume', selection) : undefined}
      onDelete={canCancelSel ? () => askCancel(selection) : undefined} />
  {/if}
{/snippet}

<!-- ───────── Layouts -->
{#if mobile}
  <main class="phone" use:dragSelect={{ selected: () => selectedIds, apply: (ids) => (selectedIds = ids), touch: true }}>
    {#if tab === 'ready'}
      <ReadyTable items={completed} {platform} {selectedIds} busyIds={commandIds} bind:query={readyQuery}
        onToggle={toggle} onActivate={activate} onReveal={reveal} onMenu={openMenu} />
    {:else}
      {@render phoneHero()}
      {@render pasteField()}
      {@render list()}
    {/if}
    {#if !native}<p class="preview-tag" style="align-self: center">Preview · sample data</p>{/if}
  </main>
  <div class="dock-fade"></div>
  {#if selecting}
    {@render selectionBar()}
  {:else}
    <nav class="dock" aria-label="Main" transition:rise|global>
      <button type="button" class="tab" aria-pressed={tab === 'all'} aria-label={'Downloads, ' + downloads.length} onclick={() => (tab = 'all')}><IconList size={19} />{downloads.length}</button>
      <button type="button" class="tab" aria-pressed={tab === 'ready'} aria-label={'Ready, ' + completed.length} onclick={() => (tab = 'ready')}><IconCheck size={19} />{completed.length}</button>
      <button type="button" class="tab icon" aria-label="Settings" onclick={() => (settingsOpen = true)}><IconSettings size={20} /></button>
    </nav>
  {/if}
{:else}
  <div class="app" use:dragSelect={{ selected: () => selectedIds, apply: (ids) => (selectedIds = ids), touch: false }}>
    <header class="topbar">
      <nav class="tabs" aria-label="Show">
        <button type="button" aria-pressed={tab === 'all'} onclick={() => (tab = 'all')} data-tip="Downloads"><IconList size={17} />{downloads.length}</button>
        <button type="button" aria-pressed={tab === 'ready'} onclick={() => (tab = 'ready')} data-tip="Ready"><IconCheck size={17} />{completed.length}</button>
      </nav>
      <span class="spacer"></span>
      {#if !native}<span class="preview-tag">Preview · sample data</span>{/if}
      {#if bySection.active.length}
        <IconButton label="Pause all" variant="soft" onclick={() => bulk('pause', bySection.active.concat(bySection.queued))}><IconPause size={18} /></IconButton>
      {/if}
      <IconButton label={allState === true ? 'Select none' : 'Select all'} tip="Select all (⌘A)" variant="soft" onclick={selectAll}><IconSelectAll size={18} /></IconButton>
      <IconButton label="Settings" variant="soft" onclick={() => (settingsOpen = true)}><IconSettings size={18} /></IconButton>
    </header>
    <main class="page" class:wide={tab === 'ready'}>
      {#if tab === 'ready'}
        <ReadyTable items={completed} {platform} {selectedIds} busyIds={commandIds} bind:query={readyQuery}
          onToggle={toggle} onActivate={activate} onReveal={reveal} onMenu={openMenu} />
      {:else}
        {@render heroBlock(96)}
        {@render pasteField()}
        {@render list()}
      {/if}
    </main>
    {@render selectionBar()}
  </div>
{/if}

<!-- ───────── Overlays -->
{#if menu}
  {@const several = selection.length > 1 && selectedIds.has(menu.item.id)}
  <Menu title={several ? `${selection.length} selected` : menu.item.fileName} items={several ? bulkMenuItems() : menuItems(menu.item)} x={menu.x} y={menu.y} onClose={() => (menu = undefined)} />
{/if}

{#if sheetItem}
  {@const item = sheetItem}
  <ActionSheet title={item.fileName} onClose={() => (sheetItem = undefined)}>
    <SheetAction label="Select" icon={IconCircleCheck} onclick={() => sheetDo((target) => toggle(target))} />
    {#if pausableStates.has(item.state)}
      <SheetAction label="Pause" icon={IconPause} onclick={() => sheetDo((target) => runCommand('pause', target))} />
    {:else if linkExpired(item)}
      <SheetAction label="Fresh link" icon={IconLink} onclick={() => sheetDo((target) => askFreshLink(target))} />
    {:else if item.state === 'paused' || item.state === 'failed'}
      <SheetAction label={item.state === 'failed' ? 'Retry' : 'Resume'} icon={item.state === 'failed' ? IconRetry : IconPlay} onclick={() => sheetDo((target) => runCommand('resume', target))} />
    {:else if item.state === 'completed'}
      <SheetAction label={phoneStorage ? 'Save' : 'Folder'} icon={phoneStorage ? IconSave : IconFolder} onclick={() => sheetDo((target) => reveal(target))} />
    {/if}
    <SheetAction label="Link" icon={IconCopy} onclick={() => sheetDo((target) => copyLink(target))} />
    <SheetAction label="Details" icon={IconInfo} onclick={() => sheetDo((target) => { detailsId = target.id; })} />
    <SheetAction label="Delete" icon={IconTrash} danger onclick={() => sheetDo((target) => askCancel([target]))} />
  </ActionSheet>
{/if}

{#if details}
  <Panel title="Details" page={mobile} onClose={() => (detailsId = '')}>
    <Details item={details} busy={commandIds.has(details.id)} {platform} onCommand={(command, target) => runCommand(command, target)}
      onReveal={reveal} onCopy={copyLink} onCancel={(target) => askCancel([target])} onFreshLink={askFreshLink} />
  </Panel>
{/if}

{#if settingsOpen}
  <Panel title="Settings" page={mobile} onClose={() => (settingsOpen = false)}>
    <Settings bind:nativeQueue bind:themeId bind:appearance bind:connections shownThemeId={shownTheme.id} desktop={platform === 'desktop' || platform === 'preview'} onError={message => notify(message, 'error')} engine={engineSettings}
      onMaxActive={(count) => applySettings(setMaxActive(count))} onSpeedLimit={(bps) => applySettings(setSpeedLimit(bps))} />
    <Devices bind:this={devicesPanel} {platform} {mobile} {notify} onDevices={(value) => (pairedDevices = value)} />
  </Panel>
{/if}

{#if native}
  <UpdatePrompt bind:this={updatePrompt} bind:open={updateOpen} transferring={bySection.active.length > 0} {notify} />
{/if}

<AddDownloadDialog bind:this={addDialog} bind:open={addOpen} {platform} {mobile} defaultConnections={connections}
  prefill={addPrefill} incoming={incomingDownload} devices={pairedDevices} onSent={sentAdded} onAdded={added} onBrowserFallback={() => notify('Chrome will continue the download.')} />

<Modal bind:open={freshOpen} title="Use a fresh link" closable={false}>
  <ModalText description>
    {freshTarget?.fileName} keeps {freshTarget ? units(freshTarget.bytesWritten) : ''} already saved. BodoDownload checks the new link points to the same file, then fetches only what's missing.
  </ModalText>
  <form class="form-fields" novalidate onsubmit={(event) => { event.preventDefault(); void submitFreshLink(); }}>
    <label class="field">New link
      <input type="url" bind:value={freshValue} placeholder="https://…" autocomplete="off" autocapitalize="none" spellcheck="false" required>
    </label>
    {#if freshError}<p class="form-error" role="alert">{freshError}</p>{/if}
    <ModalFooter>
      <Dialog.Close>{#snippet child({ props })}<Button {...props}>Not now</Button>{/snippet}</Dialog.Close>
      <Button variant="primary" type="submit" disabled={freshBusy || !freshValue.trim()}>{freshBusy ? 'Checking…' : 'Resume'}</Button>
    </ModalFooter>
  </form>
</Modal>

<Modal bind:open={cancelOpen} closable={false}
  title={cancelTargets.length === 1 ? 'Delete this download?' : `Delete ${cancelTargets.length} downloads?`}>
  <ModalText description>
    {#if cancelTargets.length === 1}<b class="dialog-name">{cancelTargets[0]?.fileName}</b>{/if}
    {cancelTargets.length === 1 ? 'It leaves' : 'They leave'} the list.
    {#if cancelTargets.some(item => ['preparing', 'downloading', 'retrying', 'verifying', 'finalizing'].includes(item.state))} {cancelTargets.length === 1 ? 'It stops downloading.' : 'Any still downloading stop.'}{/if}
  </ModalText>
  {#if phoneStorage}
    <ModalText>The file is deleted from this device too. Copies you saved stay.</ModalText>
  {:else}
    <div class="srow delete-files">
      <span class="sl" id="delete-files-label">Also delete the files<small>{deleteFiles ? 'Files go to the Trash.' : 'Files stay where they are.'}</small></span>
      <Switch checked={deleteFiles} labelledby="delete-files-label" onchange={(next) => (deleteFiles = next)} />
    </div>
  {/if}
  <ModalFooter>
    <Dialog.Close>{#snippet child({ props })}<Button {...props}>Keep</Button>{/snippet}</Dialog.Close>
    <Button variant="danger" onclick={confirmCancel}>Delete</Button>
  </ModalFooter>
</Modal>

{#if toast}
  <Toast message={toast.message} kind={toast.kind} action={toast.action} onHold={(on) => holdToast('pointer', on)}
    bottom={mobile ? 'calc(92px + env(safe-area-inset-bottom))' : selecting ? '96px' : undefined} />
{/if}
