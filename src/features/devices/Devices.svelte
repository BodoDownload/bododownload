<script lang="ts">
  import Button from '$lib/ui/Button.svelte';
  import IconButton from '$lib/ui/IconButton.svelte';
  import { onDestroy, onMount } from 'svelte';
  import { Dialog } from 'bits-ui';
  import { IconBack, IconCheck, IconClipboard, IconFile, IconClock, IconClose, IconCopy, IconFolder, IconLaptop, IconOffline, IconPhone, IconPlus, IconQr, IconScan, IconTrash } from '$lib/icons';
  import PairQr from '$features/devices/PairQr.svelte';
  import { chooseDirectory, units, type RuntimePlatform } from '$lib/api/downloads';
  import {
    INVITE_SECONDS, createInvite, deviceSpace, encodeInvite, forgetDevice, incomingPeers, lanError, listDevices, pairDevice,
    parseInvite, receiveStatus, revokePeer, setReceiving, type Device, type Peer, type ReceiveStatus,
  } from '$lib/api/lan';

  let { platform, mobile, notify, onDevices }: {
    platform: RuntimePlatform | undefined;
    mobile: boolean;
    notify: (message: string, kind?: 'success' | 'error') => void;
    onDevices?: (devices: Device[]) => void;
  } = $props();

  let canReceive = $derived(platform === 'desktop' || platform === 'preview');
  let receive = $state.raw<ReceiveStatus>();
  let peers = $state.raw<Peer[]>([]);
  let devices = $state.raw<Device[]>([]);
  let reach = $state<Record<string, { free?: number; problem?: 'offline' | 'unpaired' }>>({});
  let switching = $state(false);

  async function load() {
    try {
      devices = await listDevices();
      onDevices?.(devices);
      for (const device of devices) void checkDevice(device);
      if (canReceive) {
        receive = await receiveStatus();
        peers = receive.running ? await incomingPeers() : [];
      }
    } catch (error) {
      notify(lanError(error).message, 'error');
    }
  }

  async function checkDevice(device: Device) {
    try {
      const space = await deviceSpace(device.id);
      reach = { ...reach, [device.id]: { free: space.availableBytes } };
    } catch (error) {
      reach = { ...reach, [device.id]: { problem: lanError(error).code === 'unauthorized' ? 'unpaired' : 'offline' } };
    }
  }

  onMount(load);

  async function toggleReceiving() {
    if (switching || !receive) return;
    switching = true;
    try {
      receive = await setReceiving(!receive.enabled);
      if (receive.error) notify(receive.error, 'error');
      peers = receive.running ? await incomingPeers() : [];
    } catch (error) {
      notify(lanError(error).message, 'error');
    } finally {
      switching = false;
    }
  }

  async function chooseFolder() {
    try {
      const folder = await chooseDirectory();
      if (folder && receive) receive = await setReceiving(receive.enabled, folder);
    } catch (error) {
      notify(lanError(error).message, 'error');
    }
  }

  async function revoke(peer: Peer) {
    try {
      await revokePeer(peer.peerId);
      peers = peers.filter(other => other.peerId !== peer.peerId);
      notify(`${peer.deviceName} can no longer send here.`);
    } catch (error) {
      notify(lanError(error).message, 'error');
    }
  }

  async function forget(device: Device) {
    try {
      await forgetDevice(device.id);
      devices = devices.filter(other => other.id !== device.id);
      onDevices?.(devices);
    } catch (error) {
      notify(lanError(error).message, 'error');
    }
  }

  function folderName(path: string | null) {
    if (!path) return 'Downloads';
    return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
  }

  // ── Invite: a computer shows a QR code that lasts two minutes and renews itself.
  let inviteOpen = $state(false);
  let inviteText = $state('');
  let allowCopy = $state(true);
  let secondsLeft = $state(INVITE_SECONDS);
  let paired = $state.raw<Peer>();
  let inviteError = $state('');
  let inviteTimer: ReturnType<typeof setInterval> | undefined;
  // Wall-clock expiry: timers slow down while the window is covered, so never count ticks.
  let expiresAt = 0;
  let renewing: Promise<void> | undefined;
  let renewingFor = true;

  function newInvite(): Promise<void> {
    // A renewal already on its way for the same setting is enough; a changed setting needs its own code.
    const wanted = allowCopy;
    if (renewing && renewingFor === wanted) return renewing;
    renewingFor = wanted;
    const run: Promise<void> = (async () => {
      inviteError = '';
      try {
        const invite = await createInvite(wanted);
        if (wanted !== allowCopy) return;
        inviteText = encodeInvite(invite);
        expiresAt = Date.now() + (INVITE_SECONDS - 2) * 1000;
        secondsLeft = INVITE_SECONDS - 2;
      } catch (error) {
        inviteError = lanError(error).message;
      } finally {
        if (renewingFor === wanted) renewing = undefined;
      }
    })();
    renewing = run;
    return run;
  }

  async function freshInvite() {
    secondsLeft = Math.max(0, Math.ceil((expiresAt - Date.now()) / 1000));
    if (secondsLeft <= 0) await newInvite();
  }

  async function openInvite() {
    paired = undefined;
    inviteText = '';
    inviteOpen = true;
    const known = new Set(peers.map(peer => peer.peerId));
    await newInvite();
    clearInterval(inviteTimer);
    inviteTimer = setInterval(async () => {
      if (!inviteOpen) { clearInterval(inviteTimer); return; }
      void freshInvite();
      if (Date.now() % 2000 < 1000) {
        try {
          const now = await incomingPeers();
          const fresh = now.find(peer => !known.has(peer.peerId));
          if (fresh) { peers = now; paired = fresh; clearInterval(inviteTimer); }
        } catch {
          // The next tick tries again.
        }
      }
    }, 1000);
  }

  async function copyInvite() {
    try {
      await freshInvite();
      await navigator.clipboard.writeText(inviteText);
      notify('Code copied. Paste it in BodoDownload on the other device.');
    } catch {
      notify('Copy the code by hand.', 'error');
    }
  }

  onDestroy(() => clearInterval(inviteTimer));
  onMount(() => {
    const wake = () => { if (inviteOpen && !document.hidden) void freshInvite(); };
    document.addEventListener('visibilitychange', wake);
    return () => document.removeEventListener('visibilitychange', wake);
  });

  // ── Add a device to send to: scan its QR code (phone) or paste the code.
  let addOpen = $state(false);
  let code = $state('');
  let adding = $state(false);
  let addError = $state('');

  function openAdd() { code = ''; addError = ''; addOpen = true; }

  let scanning = $state(false);

  // The camera runs behind a transparent page, so the viewfinder, hint and close button are ours.
  async function scanCode() {
    addError = '';
    try {
      const scanner = await import('@tauri-apps/plugin-barcode-scanner');
      let permission = await scanner.checkPermissions();
      if (permission !== 'granted') permission = await scanner.requestPermissions();
      if (permission !== 'granted') { addError = 'Allow the camera to scan the code, or paste the code instead.'; return; }
      scanning = true;
      document.documentElement.classList.add('scanning');
      const result = await scanner.scan({ windowed: true, formats: [scanner.Format.QRCode] });
      stopScanLayer();
      code = result.content;
      await pair();
    } catch (error) {
      const wasScanning = scanning;
      stopScanLayer();
      const message = lanError(error).message;
      if (wasScanning && !/cancel/i.test(message)) addError = 'The camera couldn’t open here. Paste the code instead.';
    }
  }

  function stopScanLayer() {
    scanning = false;
    document.documentElement.classList.remove('scanning');
  }

  async function cancelScan() {
    stopScanLayer();
    try { await (await import('@tauri-apps/plugin-barcode-scanner')).cancel(); } catch { /* already closed */ }
  }

  onDestroy(() => { if (scanning) void cancelScan(); });

  async function pasteCode() {
    try { code = (await navigator.clipboard.readText()).trim(); } catch { addError = 'Paste the code with your device’s Paste command.'; }
  }

  async function pair() {
    if (adding) return;
    const invite = parseInvite(code);
    if (!invite) { addError = 'That isn’t a BodoDownload pairing code. Open Settings › Add a device on the computer to show one.'; return; }
    adding = true;
    addError = '';
    try {
      const device = await pairDevice(invite);
      devices = [...devices.filter(other => other.id !== device.id), device];
      onDevices?.(devices);
      void checkDevice(device);
      addOpen = false;
      notify(`Paired with ${device.deviceName}. Choose it under Download on.`);
    } catch (error) {
      const failure = lanError(error);
      addError = failure.code === 'unauthorized'
        ? 'That code expired or was already used. Show a new one on the computer.'
        : failure.code === 'unavailable' ? 'Can’t reach that computer. Both devices need to be on the same Wi-Fi.'
        : /certificate/i.test(failure.message) ? 'That code is incomplete. Copy the whole code again, or scan it.' : failure.message;
    } finally {
      adding = false;
    }
  }

  /** Android Back: close a pairing sheet before Settings. */
  export function dismiss(): boolean {
    if (scanning) { void cancelScan(); return true; }
    if (inviteOpen) { inviteOpen = false; return true; }
    if (addOpen && !adding) { addOpen = false; return true; }
    return false;
  }

  let clock = $derived(`${Math.floor(secondsLeft / 60)}:${String(secondsLeft % 60).padStart(2, '0')}`);
</script>

{#if canReceive}
  <section class="set" aria-labelledby="set-receive">
    <h3 id="set-receive">Receive from your devices</h3>
    <div class="srow">
      <span class="sl" id="receive-label"><IconLaptop size={18} /><span>Let my devices send downloads here
        <small>{receive?.running ? `${receive.deviceName} downloads what your phone sends.` : receive?.enabled ? 'Waiting for a local network.' : 'Off. Nothing on the network can reach BodoDownload.'}</small></span></span>
      <button type="button" class="switch" role="switch" aria-checked={receive?.enabled ?? false} aria-labelledby="receive-label"
        disabled={!receive || switching} onclick={toggleReceiving}></button>
    </div>
    {#if receive?.enabled}
      <div class="srow">
        <span class="sl"><IconFolder size={18} /><span>Save to<small title={receive.destination ?? undefined}>{folderName(receive.destination)}</small></span></span>
        <IconButton label="Choose folder" variant="soft" onclick={chooseFolder}><IconFolder size={18} /></IconButton>
      </div>
      {#each peers as peer (peer.peerId)}
        <div class="dev">
          <span class="dtile"><IconPhone size={20} /></span>
          <span class="dmain"><b>{peer.deviceName}</b><small>Can send downloads here{peer.allowCopy ? ' · can reuse files' : ''}</small></span>
          <IconButton label={'Stop ' + peer.deviceName + ' sending here'} tip="Unpair" variant="soft" onclick={() => revoke(peer)}><IconTrash size={17} /></IconButton>
        </div>
      {/each}
      <Button class="devices-add" disabled={!receive.running} onclick={openInvite}><IconQr size={18} /> Add a device</Button>
    {/if}
  </section>
{/if}

<section class="set" aria-labelledby="set-send">
  <h3 id="set-send">Download on</h3>
  {#each devices as device (device.id)}
    {@const state = reach[device.id]}
    <div class="dev" class:off={state?.problem}>
      <span class="dtile"><IconLaptop size={20} /></span>
      <span class="dmain"><b>{device.deviceName}</b>
        <small>
          {#if state?.free !== undefined}{units(state.free)} free
          {:else if state?.problem === 'unpaired'}Unpaired on that computer. Remove it, then add it again.
          {:else if state?.problem === 'offline'}<IconOffline size={13} /> Not reachable now
          {:else}Checking…{/if}
        </small>
      </span>
      <IconButton label={'Remove ' + device.deviceName} tip="Remove" variant="soft" onclick={() => forget(device)}><IconTrash size={17} /></IconButton>
    </div>
  {:else}
    <p class="hint">Pair a computer, then pick it in New download. It downloads the file itself, at its own speed and on its own disk.</p>
  {/each}
  <Button class="devices-add" onclick={openAdd}>{#if platform === 'android'}<IconScan size={18} />{:else}<IconPlus size={18} />{/if} Add a computer</Button>
</section>

<Dialog.Root bind:open={inviteOpen}>
  <Dialog.Portal>
    <Dialog.Overlay class="dialog-overlay pair-layer" />
    <Dialog.Content class={mobile ? 'dialog phone-page pair-layer' : 'dialog pair-dialog pair-layer'}>
      {#if mobile}
        <div class="phone-page-head">
          <Dialog.Close>{#snippet child({ props })}<IconButton {...props} label="Back" tip={false} variant="soft" size="lg"><IconBack size={22} /></IconButton>{/snippet}</Dialog.Close>
          <Dialog.Title>Add a device</Dialog.Title>
        </div>
      {:else}
        <div class="dialog-head">
          <Dialog.Title>Add a device</Dialog.Title>
          <Dialog.Close>{#snippet child({ props })}<IconButton {...props} label="Close" tip={false} variant="soft"><IconClose size={18} /></IconButton>{/snippet}</Dialog.Close>
        </div>
      {/if}
      {#if paired}
        <div class="paired" role="status">
          <span class="ok"><IconCheck size={30} stroke={2.6} /></span>
          <b>{paired.deviceName} is paired</b>
          <p>It can send downloads here now. They show up in your list like any other.</p>
          <Dialog.Close>{#snippet child({ props })}<Button {...props} variant="primary">Done</Button>{/snippet}</Dialog.Close>
        </div>
      {:else}
        <Dialog.Description class="pair-lead">On your phone, open BodoDownload › Settings › Add a computer and point the camera here.</Dialog.Description>
        <div class="qr-wrap">
          {#if inviteText}<PairQr text={inviteText} />{:else}<span class="qr-shim shim"></span>{/if}
        </div>
        <div class="pair-meta">
          <span class="chip read num" data-tip="A new code appears when this one runs out"><IconClock size={16} />{clock}</span>
          <IconButton label="Copy code" variant="soft" disabled={!inviteText} onclick={copyInvite}><IconCopy size={17} /></IconButton>
        </div>
        <div class="srow">
          <span class="sl" id="copy-label"><IconFile size={18} /><span>Let it reuse files already here<small>A phone can take a finished file instead of downloading it again.</small></span></span>
          <button type="button" class="switch" role="switch" aria-checked={allowCopy} aria-labelledby="copy-label"
            onclick={() => { allowCopy = !allowCopy; void newInvite(); }}></button>
        </div>
        {#if inviteError}<p class="form-error" role="alert">{inviteError}</p>{/if}
      {/if}
    </Dialog.Content>
  </Dialog.Portal>
</Dialog.Root>

<Dialog.Root bind:open={addOpen}>
  <Dialog.Portal>
    <Dialog.Overlay class="dialog-overlay pair-layer" />
    <Dialog.Content class={mobile ? 'dialog phone-page pair-layer' : 'dialog pair-dialog pair-layer'}
      onEscapeKeydown={(event) => { if (adding) event.preventDefault(); }} onInteractOutside={(event) => { if (adding) event.preventDefault(); }}>
      <form novalidate onsubmit={(event) => { event.preventDefault(); void pair(); }}>
        {#if mobile}
          <div class="phone-page-head">
            <Dialog.Close disabled={adding}>{#snippet child({ props })}<IconButton {...props} label="Back" tip={false} variant="soft" size="lg"><IconBack size={22} /></IconButton>{/snippet}</Dialog.Close>
            <Dialog.Title>Add a computer</Dialog.Title>
          </div>
        {:else}
          <div class="dialog-head">
            <Dialog.Title>Add a computer</Dialog.Title>
            <Dialog.Close disabled={adding}>{#snippet child({ props })}<IconButton {...props} label="Close" tip={false} variant="soft"><IconClose size={18} /></IconButton>{/snippet}</Dialog.Close>
          </div>
        {/if}
        <Dialog.Description class="pair-lead">On the computer, open BodoDownload › Settings › Add a device. Both need the same Wi-Fi.</Dialog.Description>
        {#if platform === 'android'}
          <Button variant="primary" size="xl" class="scan-cta" disabled={adding} onclick={scanCode}><IconScan size={20} /> Scan the code</Button>
          <p class="or"><span>or paste it</span></p>
        {/if}
        <div class="field">
          <div class="code-row">
            <textarea class="input code" rows="3" bind:value={code} placeholder="BODO1 …" aria-label="Pairing code"
              autocomplete="off" autocapitalize="none" spellcheck="false" oninput={() => (addError = '')}></textarea>
            <IconButton label="Paste code" variant="soft" size="lg" disabled={adding} onclick={pasteCode}><IconClipboard size={20} /></IconButton>
          </div>
        </div>
        {#if addError}<p class="form-error" role="alert">{addError}</p>{/if}
        <div class="dialog-foot">
          <Button variant="primary" type="submit" disabled={adding || !code.trim()}>{adding ? 'Pairing…' : 'Pair'}</Button>
        </div>
      </form>
    </Dialog.Content>
  </Dialog.Portal>
</Dialog.Root>

{#if scanning}
  <div class="scan-layer" role="dialog" aria-label="Scan the pairing code">
    <div class="scan-frame" aria-hidden="true"></div>
    <p class="scan-hint">Point the camera at the code on the computer</p>
    <IconButton label="Stop scanning" tip={false} class="scan-close" onclick={cancelScan}><IconClose size={22} /></IconButton>
  </div>
{/if}

<style>
  :global(html.scanning), :global(html.scanning body) { background: transparent !important; }
  :global(html.scanning body *) { visibility: hidden; }
  :global(html.scanning .scan-layer), :global(html.scanning .scan-layer *) { visibility: visible; }
  .scan-layer { position: fixed; inset: 0; z-index: 200; pointer-events: auto; display: grid; place-items: center; }
  .scan-frame { width: min(68vw, 280px); aspect-ratio: 1; border-radius: 28px; box-shadow: 0 0 0 100vmax rgba(0, 0, 0, .55); outline: 3px solid #fff; outline-offset: -3px; }
  .scan-hint { position: absolute; top: calc(50% + min(34vw, 140px) + 24px); left: 24px; right: 24px; margin: 0; text-align: center; color: #fff; font-size: 15px; line-height: 21px; font-weight: 500; }
  .scan-layer :global(.scan-close) { position: absolute; top: calc(env(safe-area-inset-top, 0px) + 16px); right: 16px; width: 48px; height: 48px; border-radius: 999px; background: rgba(0, 0, 0, .5); color: #fff; border: 0; display: grid; place-items: center; }
  @media (prefers-reduced-motion: no-preference) { .scan-frame { transition: opacity 200ms cubic-bezier(0.23, 1, 0.32, 1); @starting-style { opacity: 0; } } }

  .dev { display: flex; align-items: center; gap: 12px; min-height: 56px; padding: 8px 8px 8px 10px; border-radius: var(--r-l, 16px); background: var(--surface); box-shadow: var(--e1); }
  .dev.off .dtile { opacity: .5; }
  .dtile { width: 38px; height: 38px; border-radius: 12px; display: flex; align-items: center; justify-content: center; flex: none; background: var(--fill); }
  .dmain { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 2px; }
  .dmain b { font-weight: 600; font-size: 15px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .dmain small { font-size: 12.5px; font-weight: 500; color: var(--mute); display: flex; align-items: center; gap: 4px; }
  :global(.btn.devices-add) { align-self: flex-start; }
  .hint { font-size: 13px; color: var(--mute); line-height: 1.45; }
  :global(.pair-lead) { font-size: 14px; color: var(--mute); line-height: 1.45; margin-bottom: 18px; }
  /* Above Settings, which is itself a layer over the list. */
  :global(.dialog-overlay.pair-layer) { z-index: 80; }
  :global(.dialog.pair-layer) { z-index: 81; }
  :global(.pair-dialog) { width: min(400px, calc(100vw - 32px)); }
  .qr-wrap { display: flex; justify-content: center; }
  .qr-shim { display: block; width: 232px; height: 232px; border-radius: 22px; }
  .pair-meta { display: flex; justify-content: center; align-items: center; gap: 8px; margin: 14px 0 18px; }
  .paired { display: flex; flex-direction: column; align-items: center; text-align: center; gap: 10px; padding: 18px 0 4px; }
  .paired .ok { width: 64px; height: 64px; border-radius: 32px; display: flex; align-items: center; justify-content: center; background: var(--accent); color: var(--on-accent); animation: pop 320ms var(--ease-out); }
  .paired b { font-size: 18px; font-weight: 600; }
  .paired p { font-size: 14px; color: var(--mute); margin-bottom: 10px; }
  :global(.btn.scan-cta) { width: 100%; }
  .or { display: flex; align-items: center; gap: 10px; margin: 16px 0; color: var(--mute); font-size: 12.5px; font-weight: 600; }
  .or::before, .or::after { content: ''; flex: 1; height: 1px; background: var(--line); }
  .code-row { display: flex; gap: 8px; align-items: flex-start; }
  .code { flex: 1; height: auto; min-height: 84px; padding: 12px 14px; resize: none; font: 500 13px/1.4 ui-monospace, Menlo, monospace; word-break: break-all; }
  @keyframes pop { from { transform: scale(.9); opacity: 0; } }
  @media (prefers-reduced-motion: reduce) { .paired .ok { animation: fade 150ms ease; } }
</style>
