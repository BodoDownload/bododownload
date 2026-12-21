<!--
  The small window a browser download opens in (index.html#offer). It shows only the
  New download card under the BodoDownload brand, so the main window stays where it is.
-->
<script lang="ts">
  import { onMount } from 'svelte';
  import { listen } from '@tauri-apps/api/event';
  import { getCurrentWindow, LogicalSize } from '@tauri-apps/api/window';
  import AddDownloadDialog from '$features/downloads/AddDownloadDialog.svelte';
  import Octopus from '$lib/brand/Octopus.svelte';
  import { applyTheme, resolveTheme, type Appearance } from '$lib/design/theme';
  import { DEFAULT_REQUEST_LIMIT, declineBrowserDownload, defaultDirectory, native, takeIncomingDownload, waitForBrowserOfferEnd, type IncomingDownload } from '$lib/api/downloads';
  import { offerWindowDone } from '$lib/api/browser';

  let incoming = $state.raw<IncomingDownload>();
  let open = $state(false);
  let anyAccepted = false;
  let handled = false;
  let checking = false;
  let dialog = $state<ReturnType<typeof AddDownloadDialog>>();
  let connections = $state(DEFAULT_REQUEST_LIMIT);

  // An existing offer window can receive more links after Settings changes.
  function readPreferences() {
    let id = 'lime';
    let appearance: Appearance = 'auto';
    connections = DEFAULT_REQUEST_LIMIT;
    try {
      id = localStorage.getItem('bododownload.themeId') ?? id;
      const stored = localStorage.getItem('bododownload.appearance');
      if (stored === 'auto' || stored === 'light' || stored === 'dark') appearance = stored;
      const limit = Number(localStorage.getItem('bododownload.connections'));
      if (Number.isInteger(limit) && limit >= 1 && limit <= 64) connections = limit;
    } catch { /* Start with defaults if storage is unavailable. */ }
    applyTheme(resolveTheme(id, appearance, matchMedia('(prefers-color-scheme: dark)').matches));
  }

  async function next() {
    if (open || incoming || checking) return;
    checking = true;
    const draft = await takeIncomingDownload().catch(() => null);
    checking = false;
    if (draft && !(draft.expiresAtMs && draft.expiresAtMs <= Date.now())) {
      readPreferences();
      incoming = draft;
      handled = false;
      open = true;
      return;
    }
    await offerWindowDone(anyAccepted);
  }

  // Keep this offer until the host receives the decision. A new link can arrive mid-command.
  $effect(() => {
    const draft = incoming;
    if (open || !draft) return;
    void (async () => {
      if (!handled && draft.offerId) {
        const expired = draft.expiresAtMs != null && Date.now() >= draft.expiresAtMs;
        if (!expired) await declineBrowserDownload(draft.offerId).catch(console.warn);
      }
      incoming = undefined;
      await next();
    })();
  });

  $effect(() => {
    const draft = incoming;
    if (!open || !draft) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    function withdraw() {
      if (!active || !open || incoming !== draft) return;
      handled = true;
      dialog?.dismissFromBack();
      // A native directory picker or an in-flight submission can defer dismissal.
      clearTimeout(timer);
      if (open) timer = setTimeout(withdraw, 250);
    }
    // Offers from current extensions have no deadline: they close only when Chrome lets go.
    if (draft.expiresAtMs) timer = setTimeout(withdraw, Math.max(0, draft.expiresAtMs - Date.now()));
    if (native && draft.offerId) void waitForBrowserOfferEnd(draft.offerId).then(withdraw).catch(console.warn);
    return () => { active = false; clearTimeout(timer); };
  });

  onMount(() => {
    document.body.classList.add('offer-window');
    void defaultDirectory().catch(() => {});
    let unlisten: (() => void) | undefined;
    if (native) void listen('browser-download-offer', () => { void next(); }).then(stop => { unlisten = stop; });
    void next();
    // Fit the window to the card, so it stays small until More options opens. Each offer gets a
    // new card, so follow whichever card is shown: watching only the first one left the window
    // shrunk to the brand when the next offer opened.
    let card: HTMLElement | undefined;
    const fit = new ResizeObserver(() => {
      if (!card?.isConnected) return;
      const height = Math.ceil(64 + card.scrollHeight);
      if (native) void getCurrentWindow().setSize(new LogicalSize(420, Math.min(height, screen.availHeight - 80))).catch(() => {});
    });
    const watch = setInterval(() => {
      const shown = document.querySelector<HTMLElement>('.modal') ?? undefined;
      if (!shown || shown === card) return;
      if (card) fit.unobserve(card);
      card = shown;
      fit.observe(card);
    }, 100);
    return () => { unlisten?.(); clearInterval(watch); fit.disconnect(); };
  });
</script>

<header class="brand">
  <Octopus size={40} label="BodoDownload" />
  <span class="word"><b>Bodo</b>Download</span>
</header>

<AddDownloadDialog bind:this={dialog} bind:open compact platform="desktop" mobile={false} defaultConnections={connections}
  {incoming} onSent={() => {}} onAdded={() => { handled = anyAccepted = true; }}
  onBrowserFallback={() => { handled = true; }} />

<style>
  .brand { position: fixed; top: 0; left: 0; right: 0; height: 64px; display: flex; align-items: center; gap: 10px; padding: 0 var(--space-5); z-index: 72; }
  .word { font-size: 17px; letter-spacing: -0.01em; color: var(--mute); }
  .word b { color: var(--ink); font-weight: 700; }
  /* The card fills the window under the brand: no scrim, no floating card. */
  :global(body.offer-window) { background: var(--bg); }
  :global(body.offer-window .overlay) { background: transparent; transition: none; }
  :global(body.offer-window .modal) { inset: 64px 0 auto 0; left: 0; top: 64px; transform: none; width: auto; max-height: none; overflow: visible; border-radius: 0; box-shadow: none; background: var(--bg); padding-top: var(--space-2); transition: none; }
</style>
