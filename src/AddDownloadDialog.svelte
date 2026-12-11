<script lang="ts">
  import { untrack } from 'svelte';
  import { Dialog } from 'bits-ui';
  import { ArrowLeft, FolderOpen, X } from '@lucide/svelte';
  import {
    acceptBrowserDownload, addDownload, chooseDirectory, defaultDirectory, suggestedName,
    type AddRequest, type Download, type IncomingDownload, type RuntimePlatform,
  } from './downloads';
  import { connectionChoices, readError } from './transfer-ui';

  let { open = $bindable(), platform, mobile, defaultConnections, incoming, onAdded, onBrowserFallback }: {
    open: boolean;
    platform: RuntimePlatform | undefined;
    mobile: boolean;
    defaultConnections: number;
    incoming: IncomingDownload | undefined;
    onAdded: (item: Download) => void;
    onBrowserFallback: () => void;
  } = $props();

  let address = $state('');
  let name = $state('');
  let directory = $state('');
  let connections = $state(1);
  let adding = $state(false);
  let choosingFolder = $state(false);
  let loadingFolder = $state(false);
  let formError = $state('');
  let invalidUrl = $state(false);
  let pasting = $state(false);
  let pasteMessage = $state('');
  let pasteAttempt = 0;
  let namePlaceholder = $derived(suggestedName(address) ?? 'Use the name from the URL');
  let addressInput: HTMLInputElement;
  let opener: HTMLElement | undefined;

  $effect(() => {
    if (!open) return;
    untrack(() => {
      address = incoming?.url ?? '';
      name = incoming?.fileName ?? '';
      formError = '';
      invalidUrl = false;
      connections = defaultConnections;
      resetPaste();
    });
  });

  $effect(() => {
    if (!open || !platform) return;
    if (untrack(() => directory)) return;
    let current = true;
    loadingFolder = true;
    async function loadFolder() {
      try {
        const folder = await defaultDirectory();
        if (current && !directory) directory = folder;
      } catch (error) {
        if (current) formError = readError(error);
      } finally {
        if (current) loadingFolder = false;
      }
    }
    void loadFolder();
    return () => {
      current = false;
      loadingFolder = false;
    };
  });

  function initialFocus(event: Event) {
    if (document.activeElement instanceof HTMLElement) opener = document.activeElement;
    if (!matchMedia('(pointer: coarse)').matches && addressInput) {
      event.preventDefault();
      addressInput.focus({ preventScroll: true });
    }
  }

  function restoreFocus(event: Event) {
    if (opener?.isConnected) {
      event.preventDefault();
      opener.focus({ preventScroll: true });
    }
    opener = undefined;
  }

  export function dismissFromBack() {
    if (!adding && !choosingFolder) open = false;
  }

  function keepOpenWhileBusy(event: Event) {
    if (adding || choosingFolder) event.preventDefault();
  }

  function downloadAddress(value: string): URL | undefined {
    try {
      const url = new URL(value.trim());
      if (['https:', 'http:'].includes(url.protocol) && url.hostname && !url.username && !url.password) return url;
    } catch {
      // URLs may be incomplete while someone is entering them.
    }
  }

  function resetPaste() {
    pasteAttempt += 1;
    pasting = false;
    pasteMessage = '';
  }

  function clearAddressError() {
    if (!invalidUrl) return;
    formError = '';
    invalidUrl = false;
  }

  function editAddress() {
    resetPaste();
    clearAddressError();
  }

  async function pasteLink() {
    if (pasting || adding || choosingFolder) return;
    const attempt = ++pasteAttempt;
    const manualPaste = 'Paste into the Download URL field using your device’s Paste command.';
    // Focus in the user gesture so the keyboard opens even if clipboard access is unavailable.
    addressInput?.focus({ preventScroll: true });
    pasteMessage = '';
    try {
      if (!navigator.clipboard?.readText) {
        pasteMessage = manualPaste;
        return;
      }
      pasting = true;
      const text = await navigator.clipboard.readText();
      if (!open || attempt !== pasteAttempt) return;
      if (!downloadAddress(text)) {
        pasteMessage = 'Copy an HTTP or HTTPS download link, then paste it here.';
        return;
      }
      address = text.trim();
      clearAddressError();
      pasteMessage = 'Link pasted.';
    } catch {
      if (open && attempt === pasteAttempt) pasteMessage = manualPaste;
    } finally {
      if (attempt === pasteAttempt) pasting = false;
    }
  }

  async function browse() {
    choosingFolder = true;
    try {
      const folder = await chooseDirectory();
      if (folder) directory = folder;
    } catch (error) {
      formError = readError(error);
    } finally {
      choosingFolder = false;
    }
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (adding || choosingFolder || !platform) return;
    resetPaste();
    formError = '';
    invalidUrl = false;
    const remote = downloadAddress(address);
    if (!remote) {
      invalidUrl = true;
      formError = 'Enter an HTTP or HTTPS link without a username or password.';
      addressInput?.focus();
      return;
    }

    if (!directory.trim()) {
      formError = 'Choose a destination folder.';
      return;
    }

    adding = true;
    try {
      const request: AddRequest = {
        url: remote.href,
        directory: directory.trim(),
        fileName: name.trim() || undefined,
        connections,
      };
      const item = incoming?.offerId ? await acceptBrowserDownload(incoming.offerId, request) : await addDownload(request);
      open = false;
      if (item) onAdded(item);
      else onBrowserFallback();
    } catch (error) {
      formError = readError(error);
    } finally {
      adding = false;
    }
  }
</script>

<Dialog.Root bind:open>
  <Dialog.Portal>
    <Dialog.Overlay class="dialog-overlay" />
    <Dialog.Content class={mobile ? "dialog phone-page phone-add-page" : "dialog dialog-add"}
      onOpenAutoFocus={initialFocus}
      onCloseAutoFocus={restoreFocus}
      onEscapeKeydown={keepOpenWhileBusy}
      onInteractOutside={keepOpenWhileBusy}>
      <form onsubmit={submit} novalidate>
        {#if mobile}
          <div class="phone-page-head">
            <Dialog.Close type="button" class="phone-icon-button" disabled={adding || choosingFolder} aria-label="Back"><ArrowLeft size={24} aria-hidden="true" /></Dialog.Close>
            <Dialog.Title>New download</Dialog.Title>
          </div>
        {:else}
          <div class="dialog-head">
            <Dialog.Title>New download</Dialog.Title>
            <Dialog.Close type="button" class="btn icon-only" disabled={adding || choosingFolder} aria-label="Close"><X size={17} aria-hidden="true" /></Dialog.Close>
          </div>
        {/if}
        <div class="form-fields">
          <div class="field">
            <label for="download-address">Download URL</label>
            <div>
              <div class="link-controls">
                <input id="download-address" type="url" bind:this={addressInput} bind:value={address} oninput={editAddress}
                  required autocomplete="off" autocapitalize="none" spellcheck="false" enterkeyhint="go"
                  readonly={!!incoming?.offerId}
                  placeholder="https://example.com/file.zip" aria-invalid={invalidUrl || undefined}
                  aria-describedby={invalidUrl ? 'add-error' : pasteMessage ? 'paste-feedback' : undefined}>
                {#if !incoming?.offerId}
                  <button class="btn paste-link" type="button" disabled={pasting || adding || choosingFolder} onclick={pasteLink}>
                    Paste link
                  </button>
                {/if}
              </div>
              <small class="paste-feedback" id="paste-feedback" role="status">{pasteMessage}</small>
            </div>
          </div>

          {#if platform === 'android'}
            <div class="field">
              <span>Destination</span>
              <p class="storage-target">BodoDownload storage</p>
              <small>When the download finishes, use Save to Files… to choose where to save a copy.</small>
            </div>
          {:else}
            <div class="field">
              <label for="destination">Destination</label>
              <div class="folder-field">
                <input id="destination" type="text" bind:value={directory} required autocomplete="off" spellcheck="false"
                  autocapitalize="none" enterkeyhint="done" placeholder="Download folder">
                {#if platform === 'desktop'}
                  <button class="btn" type="button" disabled={choosingFolder || adding} onclick={browse}><FolderOpen size={15} aria-hidden="true" /> Browse</button>
                {/if}
              </div>
            </div>
          {/if}

          <details class="advanced">
            <summary>Download options</summary>
            <label class="field"><span>File name <small>(optional)</small></span>
              <input type="text" bind:value={name} maxlength="180" placeholder={namePlaceholder} autocomplete="off" enterkeyhint="done">
            </label>
            <label class="field">Maximum connections
              <select bind:value={connections}>{#each connectionChoices as choice}<option value={choice}>{choice}</option>{/each}</select>
              <small>The server or file may support fewer connections.</small>
            </label>
          </details>

          {#if formError}<p id="add-error" class="form-error" role="alert">{formError}</p>{/if}
        </div>

        <div class="dialog-foot">
          {#if platform === 'preview' && !mobile}<span class="dialog-note">Simulated transfer</span>{/if}
          {#if !mobile}<Dialog.Close type="button" class="btn" disabled={adding || choosingFolder}>
            {incoming?.offerId ? 'Keep in Chrome' : 'Cancel'}
          </Dialog.Close>{/if}
          <button class="btn primary" type="submit" disabled={adding || choosingFolder || loadingFolder || !platform}>{adding ? 'Adding…' : 'Start download'}</button>
        </div>
      </form>
    </Dialog.Content>
  </Dialog.Portal>
</Dialog.Root>

<style>
  .link-controls {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
  }

  .link-controls input { flex: 1 1 10rem; }

  .paste-link {
    flex: none;
    max-width: 100%;
    white-space: normal;
    overflow-wrap: anywhere;
  }

  .paste-feedback:not(:empty) {
    display: block;
    margin-block-start: 0.375rem;
  }
</style>
