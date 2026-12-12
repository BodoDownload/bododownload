<script lang="ts">
  import Button from '$lib/ui/Button.svelte';
  import IconButton from '$lib/ui/IconButton.svelte';
  import { untrack } from 'svelte';
  import { Dialog } from 'bits-ui';
  import { IconBack as ArrowLeft, IconFolder as FolderOpen, IconClose as X, IconResume, IconNoResume, IconChevron, IconClipboard, IconLaptop, IconPhone, IconDesktop } from '$lib/icons';
  import { lanError, probeOnDevice, sendToDevice, type Device, type Sent } from '$lib/api/lan';
  import KindTile from '$features/downloads/KindTile.svelte';
  import {
    acceptBrowserDownload, addDownload, chooseDirectory, defaultDirectory, probeLink, suggestedName, units,
    type AddRequest, type LinkProbe, type Download, type IncomingDownload, type RuntimePlatform,
  } from '$lib/api/downloads';
  import { readError } from '$lib/format/transfer';

  let { open = $bindable(), platform, mobile, defaultConnections, prefill = '', incoming, devices = [], onSent, onAdded, onBrowserFallback }: {
    open: boolean;
    platform: RuntimePlatform | undefined;
    mobile: boolean;
    defaultConnections: number;
    prefill?: string;
    incoming: IncomingDownload | undefined;
    devices?: Device[];
    onSent?: (item: Sent) => void;
    onAdded: (item: Download) => void;
    onBrowserFallback: () => void;
  } = $props();

  let address = $state('');
  /** '' = this device; otherwise a paired device that downloads the file itself. */
  let target = $state('');
  let requestId = crypto.randomUUID();
  let targetDevice = $derived(devices.find(device => device.id === target));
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
  let probe = $state.raw<{ url: string; result?: LinkProbe; error?: string; remote?: boolean }>();
  /** The link check runs where the download will: here, or on the chosen device. */
  let probeKey = $derived(target + ' ' + address.trim());
  let namePlaceholder = $derived((probe?.url === probeKey ? probe.result?.fileName : undefined)
    ?? suggestedName(address) ?? 'Use the name from the URL');

  // Check the link while it is being entered: name, size and whether a pause can resume.
  $effect(() => {
    const value = address.trim();
    const key = probeKey;
    const device = targetDevice;
    if (!open || incoming?.offerId || !downloadAddress(value)) { untrack(() => { probe = undefined; }); return; }
    if (untrack(() => probe?.url) === key) return;
    untrack(() => { probe = { url: key, remote: Boolean(device) }; });
    const timer = setTimeout(async () => {
      try {
        const result: LinkProbe = device
          ? { fileName: name.trim() || suggestedName(value) || 'download', totalBytes: await probeOnDevice(device.id, value), resumable: true, finalUrl: value }
          : await probeLink(value);
        if (probe?.url === key) probe = { url: key, result, remote: Boolean(device) };
      } catch (error) {
        if (probe?.url === key) probe = { url: key, error: device ? lanError(error).message : readError(error), remote: Boolean(device) };
      }
    }, 450);
    return () => clearTimeout(timer);
  });
  let addressInput: HTMLInputElement;
  let opener: HTMLElement | undefined;

  $effect(() => {
    if (!open) return;
    untrack(() => {
      address = incoming?.url ?? prefill;
      name = incoming?.fileName ?? '';
      formError = '';
      invalidUrl = false;
      connections = defaultConnections;
      target = '';
      requestId = crypto.randomUUID();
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

    if (targetDevice) {
      await sendTo(targetDevice, remote);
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

  async function sendTo(device: Device, remote: URL) {
    adding = true;
    try {
      const size = await probeOnDevice(device.id, remote.href);
      if (!size) {
        formError = `This site doesn’t say how big the file is, so ${device.deviceName} can’t check it has room. Download it here instead.`;
        return;
      }
      const fileName = name.trim() || undefined;
      const started = await sendToDevice(device.id, { requestId, url: remote.href, fileName, sizeBytes: size });
      open = false;
      onSent?.({ deviceId: device.id, deviceName: device.deviceName, requestId, downloadId: started.id, fileName: started.fileName, last: started });
    } catch (error) {
      const failure = lanError(error);
      formError = failure.code === 'insufficient_space' && failure.availableBytes !== undefined && failure.requiredBytes !== undefined
        ? `${device.deviceName} has ${units(failure.availableBytes)} free; this file needs ${units(failure.requiredBytes)}.`
        : failure.code === 'unauthorized' ? `${device.deviceName} no longer accepts this device. Remove it in Settings and add it again.`
        : failure.code === 'unavailable' ? `Can’t reach ${device.deviceName}. Is it on the same Wi-Fi with BodoDownload open?`
        : failure.message;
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
            <Dialog.Close disabled={adding || choosingFolder}>{#snippet child({ props })}<IconButton {...props} label="Back" tip={false} variant="soft" size="lg"><ArrowLeft size={22} /></IconButton>{/snippet}</Dialog.Close>
            <Dialog.Title>New download</Dialog.Title>
          </div>
        {:else}
          <div class="dialog-head">
            <Dialog.Title>New download</Dialog.Title>
            <Dialog.Close disabled={adding || choosingFolder}>{#snippet child({ props })}<IconButton {...props} label="Close" tip={false} variant="soft"><X size={18} /></IconButton>{/snippet}</Dialog.Close>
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
                  <IconButton label="Paste link" variant="soft" size="lg" class="paste-link" disabled={pasting || adding || choosingFolder} onclick={pasteLink}>
                    <IconClipboard size={20} />
                  </IconButton>
                {/if}
              </div>
              <small class="paste-feedback" id="paste-feedback" role="status">{pasteMessage}</small>
              {#if probe && !pasteMessage}
                <div class="probe" role="status" aria-live="polite">
                  {#if probe.result}
                    <KindTile fileName={probe.result.fileName} size={18} />
                    <span class="probe-main">
                      <b title={probe.result.fileName}>{probe.result.fileName}</b>
                      <small>
                        {probe.result.totalBytes ? units(probe.result.totalBytes) : 'Size unknown'}
                        {#if probe.remote}<span>Checked by {targetDevice?.deviceName}</span>
                        {:else if probe.result.resumable}<span class="ok"><IconResume size={14} /> Can resume</span>
                        {:else}<span class="warn"><IconNoResume size={14} /> Restarts if paused</span>{/if}
                      </small>
                    </span>
                  {:else if probe.error}
                    <span class="probe-main"><small class="warn">{probe.error}</small></span>
                  {:else}
                    <span class="tile shim" style="width: 36px; height: 36px"></span>
                    <span class="probe-main"><span class="shim" style="height: 12px; width: 55%"></span><small>Checking link…</small></span>
                  {/if}
                </div>
              {/if}
            </div>
          </div>

          {#if devices.length && !incoming?.offerId}
            <div class="field">
              <span id="download-on">Download on</span>
              <div class="seg on-device" role="radiogroup" aria-labelledby="download-on">
                <button type="button" role="radio" aria-checked={target === ''} onclick={() => (target = '')}>
                  {#if platform === 'android'}<IconPhone size={17} />{:else}<IconDesktop size={17} />{/if}<span>This {platform === 'android' ? 'phone' : 'computer'}</span>
                </button>
                {#each devices as device (device.id)}
                  <button type="button" role="radio" aria-checked={target === device.id} title={device.deviceName} onclick={() => (target = device.id)}>
                    <IconLaptop size={17} /><span>{device.deviceName}</span>
                  </button>
                {/each}
              </div>
              {#if targetDevice}<small>{targetDevice.deviceName} downloads it into its own folder. You can follow it here.</small>{/if}
            </div>
          {/if}

          {#if targetDevice}
            <!-- The receiving device picks the folder. -->
          {:else if platform === 'android'}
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
                  <Button size="field" disabled={choosingFolder || adding} onclick={browse}><FolderOpen size={16} /> Browse</Button>
                {/if}
              </div>
            </div>
          {/if}

          <details class="advanced">
            <summary><IconChevron size={16} />Download options</summary>
            <label class="field"><span>File name <small>(optional)</small></span>
              <input type="text" bind:value={name} maxlength="180" placeholder={namePlaceholder} autocomplete="off" enterkeyhint="done">
            </label>
            <label class="field">Connections
              <input type="number" inputmode="numeric" min="1" max="16" bind:value={connections}
                onblur={() => { connections = Math.min(16, Math.max(1, Math.round(Number(connections) || defaultConnections))); }}>
              <small>The server or file may support fewer connections.</small>
            </label>
          </details>

          {#if formError}<p id="add-error" class="form-error" role="alert">{formError}</p>{/if}
        </div>

        <div class="dialog-foot">
          {#if platform === 'preview' && !mobile}<span class="dialog-note">Simulated transfer</span>{/if}
          {#if !mobile}<Dialog.Close disabled={adding || choosingFolder}>{#snippet child({ props })}<Button {...props}>
            {incoming?.offerId ? 'Keep in Chrome' : 'Cancel'}
          </Button>{/snippet}</Dialog.Close>{/if}
          <Button variant="primary" type="submit" disabled={adding || choosingFolder || loadingFolder || !platform}>{adding ? (targetDevice ? 'Sending…' : 'Adding…') : targetDevice ? `Download on ${targetDevice.deviceName}` : 'Start download'}</Button>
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

  .link-controls :global(.paste-link) { flex: none; align-self: center; }

  .on-device { flex-wrap: wrap; }
  .on-device button { display: inline-flex; align-items: center; justify-content: center; gap: 6px; min-width: 0; }
  .on-device button span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  .paste-feedback:not(:empty) {
    display: block;
    margin-block-start: 0.375rem;
  }
</style>
