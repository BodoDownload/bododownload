<script lang="ts">
  import { Button, IconButton, Modal, ModalFooter, Segmented } from '$lib/ui';
  import { untrack } from 'svelte';
  import MidName from '$features/downloads/MidName.svelte';
  import { Dialog } from 'bits-ui';
  import { IconFolder as FolderOpen, IconResume, IconNoResume, IconChevron, IconClipboard, IconLaptop, IconPhone, IconDesktop } from '$lib/icons';
  import { deviceLabel, mobileDevice, lanError, probeOnDevice, sendToDevice, type Device, type Sent } from '$lib/api/lan';
  import KindTile from '$features/downloads/KindTile.svelte';
  import {
    acceptBrowserDownload, addDownload, chooseDirectory, defaultDirectory, probeLink, suggestedName, units,
    type AddRequest, type LinkProbe, type Download, type IncomingDownload, isPhone, type RuntimePlatform,
  } from '$lib/api/downloads';
  import { readError } from '$lib/format/transfer';

  let { open = $bindable(), platform, mobile, defaultConnections, prefill = '', incoming, devices = [], compact = false, onSent, onAdded, onBrowserFallback }: {
    open: boolean;
    platform: RuntimePlatform | undefined;
    mobile: boolean;
    defaultConnections: number;
    prefill?: string;
    incoming: IncomingDownload | undefined;
    devices?: Device[];
    /** Browser-download window: show the file and buttons; the rest sits behind More options. */
    compact?: boolean;
    onSent?: (item: Sent) => void;
    onAdded: (item: Download) => void;
    onBrowserFallback: () => void;
  } = $props();

  let browserSeconds = $state(0);
  $effect(() => {
    const expires = incoming?.expiresAtMs;
    if (!open || !incoming?.captured || !expires) return;
    const tick = () => { browserSeconds = Math.max(0, Math.ceil((expires - Date.now()) / 1000)); };
    tick();
    const timer = setInterval(tick, 250);
    return () => clearInterval(timer);
  });

  let address = $state('');
  let expanded = $state(false);
  const folded = $derived(compact && !expanded);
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
  let probe = $state.raw<{ url: string; result?: LinkProbe; error?: string; remote?: boolean; browser?: boolean }>();
  /** The link check runs where the download will: here, or on the chosen device. */
  let probeKey = $derived(target + ' ' + address.trim());
  let namePlaceholder = $derived((probe?.url === probeKey ? probe.result?.fileName : undefined)
    ?? suggestedName(address) ?? 'Use the name from the URL');

  // Check the link while it is being entered: name, size and whether a pause can resume.
  $effect(() => {
    const value = address.trim();
    const key = probeKey;
    const device = targetDevice;
    if (open && incoming?.offerId) {
      // Chrome already knows the name and size, so show them without asking the server again.
      const offer = incoming;
      untrack(() => {
        probe = {
          url: key, browser: true,
          result: { fileName: offer.fileName || suggestedName(value) || 'download', totalBytes: offer.totalBytes, resumable: false, finalUrl: value },
        };
      });
      // An automatic capture already used the link. A second request can consume a one-use URL.
      if (!offer.captured && (!offer.fileName || !offer.totalBytes)) {
        void probeLink(value).then(result => {
          if (probe?.url !== key || !probe.result) return;
          probe = { ...probe, result: { ...probe.result,
            fileName: offer.fileName || result.fileName, totalBytes: offer.totalBytes ?? result.totalBytes } };
          if (!offer.fileName && !name.trim()) name = result.fileName;
        }, () => {});
      }
      return;
    }
    if (!open || !downloadAddress(value)) { untrack(() => { probe = undefined; }); return; }
    if (untrack(() => probe?.url) === key) return;
    untrack(() => { probe = { url: key, remote: Boolean(device) }; });
    const probeAddress = async () => {
      try {
        const result: LinkProbe = device
          ? { fileName: name.trim() || suggestedName(value) || 'download', totalBytes: await probeOnDevice(device.id, value), resumable: true, finalUrl: value }
          : await probeLink(value);
        if (probe?.url === key) probe = { url: key, result, remote: Boolean(device) };
      } catch (error) {
        if (probe?.url === key) probe = { url: key, error: device ? lanError(error).message : readError(error), remote: Boolean(device) };
      }
    };
    const timer = setTimeout(() => void probeAddress(), 450);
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
    if (matchMedia('(pointer: coarse)').matches) return;
    event.preventDefault();
    if (incoming?.offerId) (event.target as HTMLElement | null)?.querySelector<HTMLElement>('button[type="submit"]')?.focus({ preventScroll: true });
    else addressInput?.focus({ preventScroll: true });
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

    if (target && !targetDevice) {
      formError = 'This device is no longer paired. Choose another destination.';
      target = '';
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
        // Without a typed name, use the server's: signed links often end in a hash.
        fileName: name.trim() || (probe?.url === probeKey ? probe.result?.fileName : undefined) || undefined,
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

<Modal bind:open title="New download" page={mobile} size={compact ? 'sm' : 'lg'} dismissOutside={!incoming?.offerId} busy={adding || choosingFolder}
  onOpenAutoFocus={initialFocus} onCloseAutoFocus={restoreFocus}>
      <form onsubmit={submit} novalidate>
        <div class="form-fields" class:folded>
          <div class="field">
            <label for="download-address" class="fold">Download URL</label>
            <div>
              <div class="link-controls fold">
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
                      <b data-tip={probe.result.fileName}><MidName name={probe.result.fileName} /></b>
                      <small>
                        {probe.result.totalBytes ? units(probe.result.totalBytes) : 'Size unknown'}
                        {#if incoming?.captured && incoming.expiresAtMs && !adding}
                          <span role="timer" aria-live="off">Chrome resumes in {browserSeconds}s</span>
                        {:else if probe.browser}<span>From Chrome</span>
                        {:else if probe.remote}<span>Checked by {targetDevice?.deviceName}</span>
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
              <Segmented class="device-choice" labelledby="download-on" iconSize={17} value={target} onchange={(next) => (target = next)}
                options={[{ value: '', icon: isPhone(platform) ? IconPhone : IconDesktop, label: isPhone(platform) ? 'This device' : 'This computer' },
                  ...devices.map(device => ({ value: device.id, icon: mobileDevice(device.deviceName) ? IconPhone : IconLaptop, label: deviceLabel(device, devices), title: deviceLabel(device, devices) }))]} />
              {#if targetDevice}<small>{#if mobileDevice(targetDevice.deviceName)}Keep BodoDownload open on {targetDevice.deviceName}. The file saves in the app.{:else}{targetDevice.deviceName} saves the file. You can follow it here.{/if}</small>{/if}
            </div>
          {/if}

          {#if targetDevice}
            <!-- The receiving device picks the folder. -->
          {:else if isPhone(platform)}
            <div class="field">
              <span>Destination</span>
              <p class="storage-target">BodoDownload storage</p>
              <small>{#if platform === 'ios'}Keep BodoDownload open during transfers. {/if}When the download finishes, use Save to Files… to choose where to save a copy.</small>
            </div>
          {:else}
            <div class="field fold">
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

          {#if compact}
            <button type="button" class="more" aria-expanded={expanded} onclick={() => { expanded = !expanded; }}>
              <IconChevron size={16} />{expanded ? 'Fewer options' : 'More options'}
              {#if folded && directory}<span class="where" data-tip={directory}>Saves to {directory.split(/[\\/]/).filter(Boolean).at(-1)}</span>{/if}
            </button>
          {/if}

          <details class="advanced fold" class:flat={compact} open={compact || undefined}>
            <summary><IconChevron size={16} />Download options</summary>
            <label class="field"><span>File name <small>(optional)</small></span>
              <input type="text" bind:value={name} maxlength="180" placeholder={namePlaceholder} autocomplete="off" enterkeyhint="done">
            </label>
            <label class="field">Connections
              <input type="number" inputmode="numeric" min="1" max="64" bind:value={connections}
                onblur={() => { connections = Math.min(64, Math.max(1, Math.round(Number(connections) || defaultConnections))); }}>
              <small>The server or file may support fewer connections.</small>
            </label>
          </details>

          {#if formError}<p id="add-error" class="form-error" role="alert">{formError}</p>{/if}
        </div>

        <ModalFooter note={platform === 'preview' && !mobile ? 'Simulated transfer' : undefined}>
          {#if !mobile}<Dialog.Close disabled={adding || choosingFolder}>{#snippet child({ props })}<Button {...props}>
            Cancel
          </Button>{/snippet}</Dialog.Close>{/if}
          <Button variant="primary" size={mobile ? 'xl' : 'md'} wide={mobile} type="submit" disabled={adding || choosingFolder || loadingFolder || !platform}>{adding ? (targetDevice ? 'Sending…' : 'Adding…') : targetDevice ? `Download on ${targetDevice.deviceName}` : 'Start download'}</Button>
        </ModalFooter>
      </form>
</Modal>

<style>
  .form-fields.folded :global(.fold) { display: none; }
  details.advanced.flat > summary { display: none; }
  .more { align-self: stretch; display: flex; align-items: center; gap: 6px; padding: 6px 0; border: 0; background: none; font: 600 13px var(--font); color: var(--ink-2); cursor: pointer; text-align: left; }
  .more :global(svg) { flex: none; transition: transform var(--dur-toggle) var(--ease-out); }
  .more[aria-expanded='true'] :global(svg) { transform: rotate(90deg); }
  .more .where { margin-left: auto; font-weight: 500; color: var(--mute); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 55%; }
  details.advanced summary { cursor: pointer; font-size: 13px; font-weight: 600; color: var(--ink-2); padding: 6px 0; list-style: none; display: inline-flex; align-items: center; gap: 6px; }
  details.advanced summary::-webkit-details-marker { display: none; }
  details.advanced summary :global(svg) { transition: transform var(--dur-toggle) var(--ease-out); }
  details.advanced[open] summary :global(svg) { transform: rotate(90deg); }
  details.advanced[open] { display: flex; flex-direction: column; gap: 14px; }

  /* ───────── Add dialog (shared with browser hand-off) */
  .folder-field { display: flex; gap: 8px; }
  .folder-field input { flex: 1; }
  .storage-target { font-size: 15px; font-weight: 600; color: var(--ink); }
  .paste-feedback { font-weight: 500; color: var(--mute); }
  .probe { display: flex; align-items: center; gap: 10px; margin-top: 8px; padding: 8px 10px; border-radius: 12px; background: var(--fill); min-height: 52px; }
  .probe-main { display: flex; flex-direction: column; gap: 4px; min-width: 0; flex: 1; }
  .probe-main b { display: flex; min-width: 0; font-size: 14px; font-weight: 600; }
  .probe-main small { display: flex; align-items: center; gap: 10px; font-size: 12.5px; color: var(--mute); font-weight: 500; }
  .probe-main small span { display: inline-flex; align-items: center; gap: 4px; }
  .probe .ok { color: var(--ink-2); }
  .probe .warn { color: var(--danger-ink); }

  .link-controls {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
  }

  .link-controls input { flex: 1 1 10rem; }

  .link-controls :global(.paste-link) { flex: none; align-self: center; }

  :global(.seg.device-choice) { flex-wrap: wrap; }
  :global(.seg.device-choice > button) { flex: 1 1 124px; }

  .paste-feedback:not(:empty) {
    display: block;
    margin-block-start: 0.375rem;
  }
</style>
