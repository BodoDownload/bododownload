<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { Dialog } from 'bits-ui';
  import { onBackButtonPress } from '@tauri-apps/api/app';
  import type { PluginListener } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import { AlertCircle, ArrowDownToLine, ArrowLeft, Check, Plus, Search, Settings2, X } from '@lucide/svelte';
  import ActiveTransfer from './ActiveTransfer.svelte';
  import AddDownloadDialog from './AddDownloadDialog.svelte';
  import DownloadQueue, { type QueueFilter } from './DownloadQueue.svelte';
  import MobileDock from './MobileDock.svelte';
  import MobileDownloads from './MobileDownloads.svelte';
  import brandMark from './assets/brand-mark.png';
  import TransferDetails from './TransferDetails.svelte';
  import {
    DEFAULT_REQUEST_LIMIT, changeDownload, declineBrowserDownload, listDownloads, native, revealDownload, runtimePlatform,
    saveDownloadCopy, sourceHost, takeIncomingDownload, type Download, type DownloadCommand, type IncomingDownload,
    type RuntimePlatform,
  } from './downloads';
  import { busyStates, connectionChoices, readError } from './transfer-ui';

  type Theme = 'system' | 'light' | 'dark';

  let downloads = $state.raw<Download[]>([]);
  let filter = $state<QueueFilter>('all');
  let query = $state('');
  let selectedId = $state('');
  let featuredId = $state('');
  let width = $state(window.innerWidth);
  let loading = $state(true);
  let platform = $state<RuntimePlatform | undefined>(native ? undefined : 'preview');
  let loadError = $state('');
  let pendingPoll = false;
  let revision = 0;

  let addOpen = $state(false);
  let incomingDownload = $state.raw<IncomingDownload>();
  let deferredIncoming: IncomingDownload | undefined;
  let pendingIncoming = false;
  let settingsOpen = $state(false);
  let detailsOpen = $state(false);
  let detailsOpener: HTMLElement | undefined;
  let cancelOpen = $state(false);
  let cancelTarget = $state.raw<Download | undefined>();

  let searchInput = $state<HTMLInputElement>();
  let searchButton = $state<HTMLButtonElement>();
  let phoneDownloads = $state<ReturnType<typeof MobileDownloads>>();
  let addDialog = $state<ReturnType<typeof AddDownloadDialog>>();
  let searchOpen = $state(false);
  let phoneScreen = $state<'downloads' | 'settings'>('downloads');

  let theme = $state<Theme>('system');
  let defaultConnections = $state(DEFAULT_REQUEST_LIMIT);
  let draftTheme = $state<Theme>('system');
  let draftConnections = $state(DEFAULT_REQUEST_LIMIT);
  let notice = $state('');
  let noticeType = $state<'success' | 'error'>('success');
  let noticeTimer: ReturnType<typeof setTimeout> | undefined;
  let commandIds = $state.raw<Set<string>>(new Set());
  let mobile = $derived(width < 840);
  let screenHasBack = $derived(addOpen || settingsOpen || detailsOpen || cancelOpen || phoneScreen === 'settings' || searchOpen);

  let visible = $derived(downloads.filter(item => matches(item, filter) && matchesQuery(item, query)));
  let featured = $derived(visible.find(item => item.id === featuredId && busyStates.has(item.state))
    ?? visible.find(item => item.state === 'downloading')
    ?? visible.find(item => busyStates.has(item.state)));
  let queueItems = $derived(featured ? visible.filter(item => item.id !== featured?.id) : visible);
  let selected = $derived((detailsOpen ? downloads : visible).find(item => item.id === selectedId) ?? featured ?? visible[0]);

  $effect(() => {
    if (mobile && settingsOpen) {
      settingsOpen = false;
      phoneScreen = 'settings';
    } else if (!mobile && phoneScreen === 'settings') {
      phoneScreen = 'downloads';
      settingsOpen = true;
    }
    if (!mobile && detailsOpen) detailsOpen = false;
  });

  $effect(() => {
    const draft = incomingDownload;
    if (!draft) return;
    if (!addOpen) {
      incomingDownload = undefined;
      if (draft.offerId) void declineBrowserDownload(draft.offerId).catch(console.warn);
      return;
    }
    if (draft.expiresAtMs) {
      const timer = setTimeout(() => addDialog?.dismissFromBack(), Math.max(0, draft.expiresAtMs - Date.now()));
      return () => clearTimeout(timer);
    }
  });

  $effect(() => {
    if (platform !== 'android' || !screenHasBack) return;
    let listener: PluginListener | undefined;
    let active = true;
    // Let Android handle Back normally at the downloads root.
    function unregister(current: PluginListener) {
      void current.unregister().catch(error => console.warn('Could not unregister Android Back listener', error));
    }
    void onBackButtonPress(() => {
      if (!active) return;
      if (cancelOpen) cancelOpen = false;
      else if (addOpen) addDialog?.dismissFromBack();
      else if (detailsOpen) detailsOpen = false;
      else if (settingsOpen) settingsOpen = false;
      else if (phoneScreen === 'settings') showPhoneDownloads();
      else if (searchOpen) {
        if (mobile) void phoneDownloads?.closeSearch();
        else void closeDesktopSearch();
      }
    }).then(current => {
      if (active) listener = current;
      else unregister(current);
    }, error => console.warn('Could not register Android Back listener', error));

    return () => {
      active = false;
      if (listener) unregister(listener);
    };
  });

  function matches(item: Download, key: QueueFilter) {
    if (key === 'all') return true;
    if (key === 'ready') return item.state === 'completed';
    return busyStates.has(item.state) || item.state === 'queued';
  }

  function matchesQuery(item: Download, input: string) {
    const normalized = input.trim().toLowerCase();
    return item.fileName.toLowerCase().includes(normalized) || sourceHost(item.url).toLowerCase().includes(normalized);
  }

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

  function canOpenIncoming() {
    return !addOpen && !settingsOpen && !detailsOpen && !cancelOpen;
  }

  async function checkIncoming() {
    if (!native || pendingIncoming || !canOpenIncoming()) return;
    pendingIncoming = true;
    try {
      const draft = deferredIncoming ?? await takeIncomingDownload();
      if (!draft) return;
      if (!canOpenIncoming()) {
        deferredIncoming = draft;
        return;
      }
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

  function updateDownloads(snapshot: Download[]) {
    const current = snapshot.find(item => item.id === featuredId && busyStates.has(item.state));
    // Keep a transferring file in place until it finishes or stops.
    featuredId = (current ?? snapshot.find(item => item.state === 'downloading')
      ?? snapshot.find(item => busyStates.has(item.state)))?.id ?? '';
    downloads = snapshot;
  }

  function mergeDownload(item: Download) {
    revision += 1;
    const updated = downloads.some(current => current.id === item.id)
      ? downloads.map(current => current.id === item.id ? item : current)
      : [item, ...downloads];
    updateDownloads(updated);
  }

  function notify(message: string, kind: 'success' | 'error' = 'success') {
    clearTimeout(noticeTimer);
    notice = message;
    noticeType = kind;
    noticeTimer = setTimeout(() => { notice = ''; }, kind === 'error' ? 6000 : 3000);
  }

  function systemTheme() {
    return matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
  }

  function renderTheme() {
    const palette = theme === 'system' ? systemTheme() : theme;
    document.documentElement.dataset.theme = palette;
    document.querySelector('meta[name="theme-color"]')?.setAttribute('content', palette === 'dark' ? '#1B211C' : '#F5F1E9');
  }

  onMount(() => {
    let unlistenIncoming: (() => void) | undefined;
    let mounted = true;
    try {
      const storedTheme = localStorage.getItem('bododownload.theme');
      if (storedTheme === 'light' || storedTheme === 'dark' || storedTheme === 'system') theme = storedTheme;
      const storedLimit = Number(localStorage.getItem('bododownload.connections'));
      if (connectionChoices.includes(storedLimit)) defaultConnections = storedLimit;
    } catch {}
    renderTheme();
    const media = matchMedia('(prefers-color-scheme: dark)');
    media.addEventListener('change', renderTheme);
    if (native) {
      void runtimePlatform().then(
        target => { platform = target; },
        error => notify(readError(error), 'error'),
      );
      void listen('browser-download-offer', () => { void checkIncoming(); }).then(unlisten => {
        if (mounted) unlistenIncoming = unlisten;
        else unlisten();
      }, error => console.warn('Could not watch browser download offers', error));
    }
    const viewport = window.visualViewport;
    function updateViewport() {
      const inset = viewport && viewport.scale === 1 ? Math.max(0, window.innerHeight - viewport.height - viewport.offsetTop) : 0;
      document.documentElement.style.setProperty('--keyboard-inset', inset + 'px');
    }
    viewport?.addEventListener('resize', updateViewport);
    viewport?.addEventListener('scroll', updateViewport);
    updateViewport();
    function refreshWhenVisible() {
      if (!document.hidden) void refresh();
      if (!document.hidden || platform === 'desktop') void checkIncoming();
    }
    refreshWhenVisible();
    const timer = setInterval(refreshWhenVisible, 1000);
    document.addEventListener('visibilitychange', refreshWhenVisible);
    return () => {
      mounted = false;
      unlistenIncoming?.();
      clearInterval(timer);
      clearTimeout(noticeTimer);
      media.removeEventListener('change', renderTheme);
      viewport?.removeEventListener('resize', updateViewport);
      viewport?.removeEventListener('scroll', updateViewport);
      document.documentElement.style.removeProperty('--keyboard-inset');
      document.removeEventListener('visibilitychange', refreshWhenVisible);
    };
  });

  function openAdd() {
    addOpen = true;
  }

  function added(item: Download) {
    mergeDownload(item);
    filter = 'all';
    query = '';
    selectedId = item.id;
    phoneScreen = 'downloads';
    searchOpen = false;
    notify(native ? 'Download added.' : 'Simulated download added.');
  }

  function openSettings() {
    if (mobile && phoneScreen === 'settings') return;
    draftTheme = theme;
    draftConnections = defaultConnections;
    if (mobile) {
      searchOpen = false;
      query = '';
      phoneScreen = 'settings';
    }
    else settingsOpen = true;
  }

  function showPhoneDownloads() {
    phoneScreen = 'downloads';
  }

  function saveSettings(event: SubmitEvent) {
    event.preventDefault();
    theme = draftTheme;
    defaultConnections = draftConnections;
    try {
      localStorage.setItem('bododownload.theme', theme);
      localStorage.setItem('bododownload.connections', String(defaultConnections));
    } catch {}
    renderTheme();
    settingsOpen = false;
    notify('Settings saved.');
  }

  function selectFilter(key: QueueFilter) {
    filter = key;
  }

  async function openDesktopSearch() {
    searchOpen = true;
    await tick();
    searchInput?.focus();
  }

  async function closeDesktopSearch() {
    query = '';
    searchOpen = false;
    await tick();
    searchButton?.focus();
  }

  function clearSearch() {
    query = '';
    if (mobile) void phoneDownloads?.focusSearch();
    else void openDesktopSearch();
  }

  function selectDownload(item: Download) {
    selectedId = item.id;
    if (mobile) {
      if (document.activeElement instanceof HTMLElement) detailsOpener = document.activeElement;
      detailsOpen = true;
    }
  }

  function restoreDetailsFocus(event: Event) {
    if (detailsOpener?.isConnected) {
      event.preventDefault();
      detailsOpener.focus({ preventScroll: true });
    }
    detailsOpener = undefined;
  }

  async function runCommand(command: DownloadCommand, item: Download) {
    if (commandIds.has(item.id)) return;
    commandIds = new Set([...commandIds, item.id]);
    try {
      mergeDownload(await changeDownload(command, item.id));
      if (command === 'cancel') notify('Download canceled.');
      else if (command === 'pause') notify('Pause requested.');
      else notify('Download queued.');
    } catch (error) {
      notify(readError(error), 'error');
    } finally {
      const remaining = new Set(commandIds);
      remaining.delete(item.id);
      commandIds = remaining;
    }
  }

  async function pauseFeatured(item: Download) {
    const previousFocus = document.activeElement;
    await runCommand('pause', item);
    await tick();
    if (previousFocus instanceof HTMLElement && !previousFocus.isConnected && document.activeElement === document.body) {
      const row = document.querySelector<HTMLElement>('[data-download-id="' + CSS.escape(item.id) + '"] .phone-transfer-title');
      (row ?? document.querySelector<HTMLElement>('.queue-filters [aria-pressed="true"]'))?.focus({ preventScroll: true });
    }
  }

  function confirmCancel(item: Download) {
    cancelTarget = item;
    cancelOpen = true;
  }

  async function cancelSelected() {
    if (!cancelTarget) return;
    cancelOpen = false;
    await runCommand('cancel', cancelTarget);
    cancelTarget = undefined;
  }

  async function copyLink(item: Download) {
    try {
      await navigator.clipboard.writeText(item.url);
      notify('Link copied.');
    } catch {
      notify('Clipboard access is unavailable.', 'error');
    }
  }

  async function openCompleted(item: Download) {
    if (commandIds.has(item.id)) return;
    commandIds = new Set([...commandIds, item.id]);
    try {
      if (platform === 'android') {
        const saved = await saveDownloadCopy(item.id);
        if (saved) notify('Copy saved.');
      } else {
        await revealDownload(item.id);
        if (!native) notify('This sample file exists only in the preview.');
      }
    } catch (error) {
      notify(readError(error), 'error');
    } finally {
      const remaining = new Set(commandIds);
      remaining.delete(item.id);
      commandIds = remaining;
    }
  }

  function handleShortcut(event: KeyboardEvent) {
    if (event.defaultPrevented || event.altKey || addOpen || settingsOpen || detailsOpen || cancelOpen) return;
    const newLink = event.key.toLowerCase() === 'n' && !event.shiftKey && (event.ctrlKey || event.metaKey);
    if (newLink) {
      event.preventDefault();
      openAdd();
      return;
    }
    if (event.ctrlKey || event.metaKey) return;
    const target = event.target;
    if (target instanceof HTMLElement && (target.matches('input, textarea, select') || target.isContentEditable)) return;
    if (event.key === '/') {
      event.preventDefault();
      if (mobile) void phoneDownloads?.focusSearch();
      else void openDesktopSearch();
    }
  }
</script>

<svelte:window bind:innerWidth={width} onkeydown={handleShortcut} />

{#snippet brand()}
  <span class="brandmark"><img src={brandMark} width="32" height="32" alt=""></span>
  <span class="brand-name">BodoDownload</span>
{/snippet}

{#snippet details()}
  <TransferDetails item={selected} busy={selected ? commandIds.has(selected.id) : false} {platform}
    onCommand={runCommand} onComplete={openCompleted} onCopy={copyLink} onCancel={confirmCancel} />
{/snippet}

{#snippet settingsFields()}
  <div class="form-fields">
    <label class="field">Appearance
      <select bind:value={draftTheme}><option value="system">Use device setting</option><option value="light">Light</option><option value="dark">Dark</option></select>
    </label>
    <label class="field">Default connection limit
      <select bind:value={draftConnections}>{#each connectionChoices as choice}<option value={choice}>{choice}</option>{/each}</select>
      <small>Applies to newly added downloads.</small>
    </label>
  </div>
{/snippet}

{#snippet activeCard()}
  {#if featured}
    <ActiveTransfer item={featured} busy={commandIds.has(featured.id)} compact={mobile}
      onSelect={selectDownload} onPause={pauseFeatured} />
  {/if}
{/snippet}

{#snippet loadFailure()}
  {#if loadError}
    <div class:phone-load-error={mobile} class:load-error={!mobile} role="alert">
      <AlertCircle size={18} aria-hidden="true" /><span>{loadError}</span>
      <button type="button" class="btn" onclick={refresh}>Retry</button>
    </div>
  {/if}
{/snippet}

{#snippet queue()}
  <DownloadQueue items={queueItems} count={visible.length} selectedId={selected?.id} compact={mobile} featured={Boolean(featured)}
    {filter} {query} {loading} error={loadError} busyIds={commandIds} {platform}
    onFilter={selectFilter} onClearSearch={clearSearch} onSelect={selectDownload} onCommand={runCommand} onComplete={openCompleted} />
{/snippet}

{#if mobile}
  <main class="phone-shell">
    {#if phoneScreen === 'settings'}
      <header class="phone-header"><h1>Settings</h1></header>
      <form class="phone-settings" onsubmit={saveSettings}>
        {@render settingsFields()}
        <button class="btn primary phone-submit" type="submit">Save settings</button>
      </form>
    {:else}
      <MobileDownloads bind:this={phoneDownloads} {brandMark} bind:query bind:searchOpen>
        {#if !native}<p class="phone-demo">Preview · sample data</p>{/if}
        {@render loadFailure()}
        {@render activeCard()}
        {@render queue()}
      </MobileDownloads>
    {/if}
    <MobileDock screen={phoneScreen} onDownloads={showPhoneDownloads} onAdd={openAdd} onSettings={openSettings} />
  </main>
{:else}
  <div class="shell">
    <aside class="rail" aria-label="BodoDownload navigation">
      <div class="brand">{@render brand()}</div>
      <nav class="nav" aria-label="Main navigation">
        <button class="navitem" type="button" aria-current="page" aria-label="Downloads" title="Downloads" onclick={() => selectFilter('all')}>
          <ArrowDownToLine size={19} aria-hidden="true" /><span class="nav-text">Downloads</span>
        </button>
      </nav>
      <div class="rail-footer">
        <button class="navitem" type="button" aria-label="Settings" title="Settings" onclick={openSettings}>
          <Settings2 size={18} aria-hidden="true" /><span class="nav-text">Settings</span>
        </button>
        {#if !native}<p class="demo" title="Browser preview with simulated transfers"><i></i><span>Preview · sample data</span></p>{/if}
      </div>
    </aside>

    <main class="workspace">
      <header class="page-header">
        <h1>Downloads</h1>
        <div class="actions">
          {#if searchOpen}
            <label class="search">
              <Search size={15} aria-hidden="true" />
              <input type="search" bind:this={searchInput} bind:value={query} aria-label="Search downloads"
                enterkeyhint="search" autocomplete="off" placeholder="Search downloads"
                onkeydown={(event) => { if (event.key === 'Escape') void closeDesktopSearch(); }}>
            </label>
            <button class="btn icon-only" type="button" aria-label="Close search" onclick={closeDesktopSearch}><X size={17} aria-hidden="true" /></button>
          {:else}
            <button class="btn icon-only" type="button" bind:this={searchButton} aria-label="Search downloads" title="Search downloads (/)" onclick={openDesktopSearch}>
              <Search size={16} aria-hidden="true" />
            </button>
          {/if}
          <button class="btn primary" type="button" onclick={openAdd} aria-haspopup="dialog"
            aria-keyshortcuts="Control+N Meta+N" title="Add link (Ctrl or Command + N)"><Plus size={17} aria-hidden="true" /> Add link</button>
        </div>
      </header>

      {@render loadFailure()}
      {@render activeCard()}

      <div class="content">
        {@render queue()}
        <aside class="panel inspector" aria-labelledby="inspect-title">
          <div class="inspect-top"><h2 id="inspect-title">Transfer details</h2></div>
          {@render details()}
        </aside>
      </div>
    </main>
  </div>
{/if}

<Dialog.Root bind:open={detailsOpen}>
  <Dialog.Portal>
    <Dialog.Overlay class="dialog-overlay" />
    <Dialog.Content class="dialog phone-page phone-details" onCloseAutoFocus={restoreDetailsFocus}>
      <div class="phone-page-head">
        <Dialog.Close class="phone-icon-button" aria-label="Back to downloads"><ArrowLeft size={24} aria-hidden="true" /></Dialog.Close>
        <Dialog.Title>Download details</Dialog.Title>
      </div>
      <div class="phone-page-content">
        {@render details()}
      </div>
    </Dialog.Content>
  </Dialog.Portal>
</Dialog.Root>

<AddDownloadDialog bind:this={addDialog} bind:open={addOpen} {platform} {mobile} {defaultConnections}
  incoming={incomingDownload} onAdded={added} onBrowserFallback={() => notify('Chrome will continue the download.')} />

<Dialog.Root bind:open={settingsOpen}>
  <Dialog.Portal>
    <Dialog.Overlay class="dialog-overlay" />
    <Dialog.Content class="dialog">
      <form onsubmit={saveSettings}>
        <div class="dialog-head"><Dialog.Title>Settings</Dialog.Title><Dialog.Close class="btn icon-only" aria-label="Close"><X size={17} aria-hidden="true" /></Dialog.Close></div>
        {@render settingsFields()}
        <div class="dialog-foot"><Dialog.Close class="btn">Cancel</Dialog.Close><button class="btn primary" type="submit">Save settings</button></div>
      </form>
    </Dialog.Content>
  </Dialog.Portal>
</Dialog.Root>

<Dialog.Root bind:open={cancelOpen}>
  <Dialog.Portal>
    <Dialog.Overlay class="dialog-overlay" />
    <Dialog.Content class="dialog">
      <div class="dialog-head"><Dialog.Title>Cancel download?</Dialog.Title><Dialog.Close class="btn icon-only" aria-label="Close"><X size={17} aria-hidden="true" /></Dialog.Close></div>
      <div class="form-fields"><Dialog.Description>Canceling {cancelTarget?.fileName} stops the transfer. Use Pause if you want to save its progress.</Dialog.Description></div>
      <div class="dialog-foot"><Dialog.Close class="btn">Keep download</Dialog.Close><button class="btn danger" type="button" onclick={cancelSelected}>Cancel download</button></div>
    </Dialog.Content>
  </Dialog.Portal>
</Dialog.Root>

{#if notice}
  <div class="notification" class:phone-notice={mobile} class:error={noticeType === 'error'} role="status">
    {#if noticeType === 'error'}<AlertCircle size={17} aria-hidden="true" />{:else}<Check size={17} aria-hidden="true" />{/if}{notice}
  </div>
{/if}
