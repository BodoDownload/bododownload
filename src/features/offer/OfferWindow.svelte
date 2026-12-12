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
  import { declineBrowserDownload, defaultDirectory, native, takeIncomingDownload, type IncomingDownload } from '$lib/api/downloads';
  import { offerWindowDone } from '$lib/api/browser';

  let incoming = $state.raw<IncomingDownload>();
  let open = $state(false);
  let accepted = false;
  let keepInBrowser = false;
  let dialog = $state<ReturnType<typeof AddDownloadDialog>>();
  let connections = $state(16);

  // The main window keeps the person's theme in local storage; this window shares it.
  function readTheme() {
    let id = 'lime';
    let appearance: Appearance = 'auto';
    try {
      id = localStorage.getItem('bododownload.themeId') ?? id;
      const stored = localStorage.getItem('bododownload.appearance');
      if (stored === 'auto' || stored === 'light' || stored === 'dark') appearance = stored;
      const limit = Number(localStorage.getItem('bododownload.connections'));
      if (Number.isInteger(limit) && limit >= 1 && limit <= 16) connections = limit;
    } catch {}
    applyTheme(resolveTheme(id, appearance, matchMedia('(prefers-color-scheme: dark)').matches));
  }

  async function next() {
    if (open) return;
    const draft = await takeIncomingDownload().catch(() => null);
    if (draft && !(draft.expiresAtMs && draft.expiresAtMs <= Date.now())) {
      incoming = draft;
      accepted = false;
      keepInBrowser = false;
      open = true;
      return;
    }
    await offerWindowDone(accepted);
  }

  // Closing the card without starting it cancels the download, like IDM; only Keep in Chrome
  // hands it back. Then the next offer shows, if one is waiting.
  $effect(() => {
    const draft = incoming;
    if (open || !draft) return;
    incoming = undefined;
    void (async () => {
      if (!accepted && draft.offerId) await declineBrowserDownload(draft.offerId, keepInBrowser).catch(console.warn);
      await next();
    })();
  });

  $effect(() => {
    const draft = incoming;
    if (!open || !draft?.expiresAtMs) return;
    const timer = setTimeout(() => dialog?.dismissFromBack(), Math.max(0, draft.expiresAtMs - Date.now()));
    return () => clearTimeout(timer);
  });

  onMount(() => {
    readTheme();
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
  {incoming} onSent={() => {}} onAdded={() => { accepted = true; }} onBrowserFallback={() => {}} onKeepInBrowser={() => { keepInBrowser = true; }} />

<style>
  .brand { position: fixed; top: 0; left: 0; right: 0; height: 64px; display: flex; align-items: center; gap: 10px; padding: 0 var(--space-5); z-index: 72; }
  .word { font-size: 17px; letter-spacing: -0.01em; color: var(--mute); }
  .word b { color: var(--ink); font-weight: 700; }
  /* The card fills the window under the brand: no scrim, no floating card. */
  :global(body.offer-window) { background: var(--bg); }
  :global(body.offer-window .overlay) { background: transparent; }
  :global(body.offer-window .modal) { inset: 64px 0 auto 0; left: 0; top: 64px; transform: none; width: auto; max-height: none; overflow: visible; border-radius: 0; box-shadow: none; background: var(--bg); padding-top: var(--space-2); animation: none; }
</style>
