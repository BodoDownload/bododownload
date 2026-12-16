<script lang="ts">
  import { Button, IconButton, Modal, ModalFooter, Segmented, Stat, Switch } from '$lib/ui';
  import { onDestroy, onMount } from 'svelte';
  import { Dialog } from 'bits-ui';
  import { IconCheck, IconClipboard, IconFile, IconClock, IconClose, IconCopy, IconDown, IconFolder, IconLaptop, IconOffline, IconPhone, IconPlus, IconQr, IconScan, IconTrash } from '$lib/icons';
  import PairQr from '$features/devices/PairQr.svelte';
  import { chooseDirectory, units, isPhone, type RuntimePlatform } from '$lib/api/downloads';
  import {
    INVITE_SECONDS, createInvite, deviceLabel, mobileDevice, deviceSpace, encodeInvite, forgetDevice, incomingPeers, lanError, listDevices, pairDevice,
    parseInvite, receiveStatus, revokePeer, setReceiving, type Device, type Peer, type ReceiveStatus,
  } from '$lib/api/lan';

  let { platform, mobile, notify, onDevices }: {
    platform: RuntimePlatform | undefined;
    mobile: boolean;
    notify: (message: string, kind?: 'success' | 'error') => void;
    onDevices?: (devices: Device[]) => void;
  } = $props();

  let phone = $derived(isPhone(platform));
  let bothWays = $state(false);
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
      receive = await receiveStatus();
      peers = await incomingPeers();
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
      peers = await incomingPeers();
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
      return true;
    } catch (error) {
      notify(lanError(error).message, 'error');
      return false;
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

  // ── Invite: either device shows a QR code that lasts two minutes and renews itself.
  let inviteOpen = $state(false);
  let inviteText = $state('');
  let allowCopy = $state(false);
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

  // Phones default to scanning. Every platform can also show or paste a code.
  let pairOpen = $state(false);
  let pane = $state<'show' | 'enter'>('show');

  export function openPair() {
    code = ''; addError = '';
    pane = phone ? 'enter' : 'show';
    bothWays = false;
    allowCopy = false;
    paired = undefined;
    pairOpen = true;
    if (pane === 'show') void openInvite();
  }

  $effect(() => { if (!pairOpen) { inviteOpen = false; clearInterval(inviteTimer); } });

  async function choosePane(next: 'show' | 'enter') {
    pane = next;
    if (next === 'show') void openInvite(); else { inviteOpen = false; clearInterval(inviteTimer); }
  }

  /** Showing a code means accepting from whoever scans it, so receiving turns on here. */
  async function ensureReceiving(): Promise<boolean> {
    if (receive?.running) return true;
    inviteError = '';
    try {
      receive = await setReceiving(true);
      if (!receive.running) { inviteError = receive.error ?? 'Connect to the same local network to pair.'; return false; }
      return true;
    } catch (error) {
      inviteError = lanError(error).message;
      return false;
    }
  }

  async function openInvite() {
    paired = undefined;
    inviteText = '';
    inviteError = '';
    inviteOpen = true;
    if (!(await ensureReceiving())) return;
    if (!inviteOpen) return;
    await newInvite();
    if (!inviteOpen) return;
    clearInterval(inviteTimer);
    inviteTimer = setInterval(() => { void freshInvite(); }, 1000);
  }

  export async function pairedHere(peerId: string) {
    await load();
    if (!inviteOpen) return;
    paired = peers.find(peer => peer.peerId === peerId);
    if (paired) {
      inviteOpen = false;
      clearInterval(inviteTimer);
    }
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

  // ── Enter another device's code: scan its QR code (phone) or paste the code.
  let code = $state('');
  let adding = $state(false);
  let addError = $state('');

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
    if (!invite) { addError = 'On the other device, open Settings › Pair a device › Show my code. Copy the whole code.'; return; }
    adding = true;
    addError = '';
    try {
      if (bothWays && !(await ensureReceiving())) { addError = inviteError; return; }
      const device = await pairDevice(invite, bothWays);
      await load();
      pairOpen = false;
      if (bothWays && !device.localPeerId) {
        notify(`You can send to ${device.deviceName}. To receive too, show your code and pair from the other device.`, 'error');
      } else {
        notify(device.localPeerId ? `Paired both ways with ${device.deviceName}.` : `Choose ${device.deviceName} in New download.`);
      }
    } catch (error) {
      const failure = lanError(error);
      addError = failure.code === 'unauthorized'
        ? 'That code expired or was already used. Show a new one on the other device.'
        : failure.code === 'unavailable' ? 'Open BodoDownload on both devices and connect them to the same network.'
        : /certificate/i.test(failure.message) ? 'That code is incomplete. Copy the whole code again, or scan it.' : failure.message;
    } finally {
      adding = false;
    }
  }

  /** Android Back: close a pairing sheet before Settings. */
  export function dismiss(): boolean {
    if (scanning) { void cancelScan(); return true; }
    if (pairOpen && !adding) { pairOpen = false; return true; }
    return false;
  }

  // Receiving and sending are separate grants. Names such as “Android phone”
  // are not identities, so never merge or revoke permissions by display name.
  type Row = { key: string; name: string; peer?: Peer; device?: Device };
  const rows = $derived.by(() => {
    const incoming = new Map(peers.map(peer => [peer.peerId, peer]));
    const result: Row[] = devices.map(device => {
      const peer = device.localPeerId ? incoming.get(device.localPeerId) : undefined;
      if (peer) incoming.delete(peer.peerId);
      return { key: 'd' + device.id, name: deviceLabel(device, devices), device, peer };
    });
    for (const peer of incoming.values()) result.push({ key: 'p' + peer.peerId, name: peer.deviceName, peer });
    return result;
  });

  async function remove(row: Row) {
    if (row.peer && !(await revoke(row.peer))) return;
    if (row.device) await forget(row.device);
  }

  let clock = $derived(`${Math.floor(secondsLeft / 60)}:${String(secondsLeft % 60).padStart(2, '0')}`);
</script>

<section class="set" aria-labelledby="set-devices">
  <h3 id="set-devices">Devices</h3>
  {#each rows as row (row.key)}
    {@const state = row.device ? reach[row.device.id] : undefined}
    <div class="dev" class:off={state?.problem}>
      <span class="dtile">{#if mobileDevice(row.device?.deviceName ?? row.name)}<IconPhone size={20} />{:else}<IconLaptop size={20} />{/if}</span>
      <span class="dmain"><b>{row.name}</b>
        <small>
          {#if row.peer && !row.device}{receive?.running ? 'Sends here' : 'Receiving off'}{row.peer.allowCopy ? ', can reuse files' : ''}{/if}
          {#if row.device}
            {#if state?.free !== undefined}{row.peer && receive?.running ? 'Paired both ways' : 'Download there'} · {units(state.free)} free
            {:else if state?.problem === 'unpaired'}Access revoked. Remove it and pair again.
            {:else if state?.problem === 'offline'}<IconOffline size={13} /> Not reachable now
            {:else}Checking…{/if}
          {/if}
        </small>
      </span>
      <IconButton label={'Remove ' + row.name} tip="Remove" variant="soft" onclick={() => remove(row)}><IconTrash size={17} /></IconButton>
    </div>
  {:else}
    <p class="hint">Start a download on your phone, tablet or computer from any paired device on the same network.</p>
  {/each}
  {#if receive}
    {#if !phone && receive.enabled}
      <div class="srow">
        <span class="sl"><IconFolder size={18} /><span>Save received downloads to<small data-tip={receive.destination ?? undefined}>{folderName(receive.destination)}</small></span></span>
        <IconButton label="Choose folder" variant="soft" onclick={chooseFolder}><IconFolder size={18} /></IconButton>
      </div>
    {/if}
    <div class="srow">
      <span class="sl" id="receive-label"><IconDown size={18} /><span>Accept from paired devices
        <small>{receive.running
          ? phone ? 'Keep BodoDownload open. Files save in the app.' : 'Paired devices can start downloads here.'
          : receive.enabled ? 'Check your network and turn receiving back on.' : 'Off. You can still send downloads.'}</small></span></span>
      <Switch checked={receive.enabled} labelledby="receive-label" disabled={switching} onchange={() => toggleReceiving()} />
    </div>
  {/if}
  <Button class="devices-add" onclick={openPair}>{#if isPhone(platform)}<IconScan size={18} />{:else}<IconPlus size={18} />{/if} Pair a device</Button>
</section>

<Modal bind:open={pairOpen} title="Pair a device" page={mobile} size="sm" raised busy={adding}>
  {#if !paired}
    <div class="panes">
      <Segmented label="Pair" value={pane} onchange={(next) => choosePane(next as 'show' | 'enter')}
        options={[{ value: 'show', label: 'Show my code', icon: IconQr }, { value: 'enter', label: phone ? 'Scan or paste' : 'Enter a code', icon: phone ? IconScan : IconPlus }]} />
    </div>
  {/if}
  {#if pane === 'show'}
    {#if paired}
      <div class="paired" role="status">
        <span class="ok"><IconCheck size={30} stroke={2.6} /></span>
        <b>{paired.deviceName} is paired</b>
        <p>{devices.some(device => device.localPeerId === paired?.peerId)
          ? 'Paired both ways. Choose either device in New download.'
          : 'It can start downloads here. You’ll see them in your queue.'}</p>
        <Dialog.Close>{#snippet child({ props })}<Button {...props} variant="primary">Done</Button>{/snippet}</Dialog.Close>
      </div>
    {:else}
      <Dialog.Description class="pair-lead">On the other device, open Settings › Pair a device. Scan or paste this code to start downloads here.</Dialog.Description>
      <div class="qr-wrap">
        {#if inviteText}<PairQr text={inviteText} />{:else}<span class="qr-shim shim"></span>{/if}
      </div>
      <div class="pair-meta">
        <Stat tip="A new code appears when this one runs out"><IconClock size={16} />{clock}</Stat>
        <IconButton label="Copy code" variant="soft" disabled={!inviteText} onclick={copyInvite}><IconCopy size={17} /></IconButton>
      </div>
      <div class="srow">
        <span class="sl" id="copy-label"><IconFile size={18} /><span>Let it reuse files already here<small>Share matching completed files with this device.</small></span></span>
        <Switch checked={allowCopy} labelledby="copy-label" onchange={(next) => { allowCopy = next; void newInvite(); }} />
      </div>
      {#if inviteError}
        <p class="form-error" role="alert">{inviteError}</p>
        <Button onclick={openInvite}>Try again</Button>
      {/if}
    {/if}
  {:else}
    <form novalidate onsubmit={(event) => { event.preventDefault(); void pair(); }}>
      <Dialog.Description class="pair-lead">On the other device, open Settings › Pair a device › Show my code. Use the same network.</Dialog.Description>
      <div class="srow two-way">
        <span class="sl" id="two-way"><IconDown size={18} /><span>Pair both ways
          <small>Also let the other device start downloads here. This turns on receiving.</small></span></span>
        <Switch checked={bothWays} labelledby="two-way" disabled={adding} onchange={(next) => (bothWays = next)} />
      </div>
      {#if isPhone(platform)}
        <Button variant="primary" size="xl" wide disabled={adding} onclick={scanCode}><IconScan size={20} /> Scan the code</Button>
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
      <ModalFooter>
        <Button variant="primary" size={mobile ? 'xl' : 'md'} wide={mobile} type="submit" disabled={adding || !code.trim()}>{adding ? 'Pairing…' : 'Pair'}</Button>
      </ModalFooter>
    </form>
  {/if}
</Modal>

{#if scanning}
  <div class="scan-layer" role="dialog" aria-label="Scan the pairing code">
    <div class="scan-frame" aria-hidden="true"></div>
    <p class="scan-hint">Point the camera at the code on the other device</p>
    <IconButton label="Stop scanning" tip={false} variant="overlay" size="xl" class="scan-close" onclick={cancelScan}><IconClose size={22} /></IconButton>
  </div>
{/if}

<style>
  :global(html.scanning), :global(html.scanning body) { background: transparent !important; }
  :global(html.scanning body *) { visibility: hidden; }
  :global(html.scanning .scan-layer), :global(html.scanning .scan-layer *) { visibility: visible; }
  .scan-layer { position: fixed; inset: 0; z-index: 200; pointer-events: auto; display: grid; place-items: center; }
  .scan-frame { width: min(68vw, 280px); aspect-ratio: 1; border-radius: 28px; box-shadow: 0 0 0 100vmax var(--veil-strong); outline: 3px solid var(--on-veil); outline-offset: -3px; }
  .scan-hint { position: absolute; top: calc(50% + min(34vw, 140px) + 24px); left: 24px; right: 24px; margin: 0; text-align: center; color: var(--on-veil); font-size: 15px; line-height: 21px; font-weight: 500; }
  .scan-layer :global(.scan-close) { position: absolute; top: calc(env(safe-area-inset-top, 0px) + 16px); right: 16px; }
  @media (prefers-reduced-motion: no-preference) { .scan-frame { transition: opacity var(--dur-modal) var(--ease-out); @starting-style { opacity: 0; } } }

  .dev { display: flex; align-items: center; gap: 12px; min-height: 56px; padding: 8px 8px 8px 10px; border-radius: var(--r-l, 16px); background: var(--surface); box-shadow: var(--e1); }
  .dev.off .dtile { opacity: .5; }
  .dtile { width: 38px; height: 38px; border-radius: 12px; display: flex; align-items: center; justify-content: center; flex: none; background: var(--fill); }
  .dmain { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 2px; }
  .dmain b { font-weight: 600; font-size: 15px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .dmain small { font-size: 12.5px; font-weight: 500; color: var(--mute); display: flex; align-items: center; gap: 4px; }
  :global(.devices-add) { align-self: flex-start; }
  .hint { font-size: 13px; color: var(--mute); line-height: 1.45; }
  :global(.pair-lead) { font-size: 14px; color: var(--mute); line-height: 1.45; margin-bottom: 18px; }
  /* Above Settings, which is itself a layer over the list. */
  .panes { margin-bottom: 18px; }
  .qr-wrap { display: flex; justify-content: center; }
  .qr-shim { display: block; width: 232px; height: 232px; border-radius: 22px; }
  .pair-meta { display: flex; justify-content: center; align-items: center; gap: 8px; margin: 14px 0 18px; }
  .paired { display: flex; flex-direction: column; align-items: center; text-align: center; gap: 10px; padding: 18px 0 4px; }
  .paired .ok { width: 64px; height: 64px; border-radius: 32px; display: flex; align-items: center; justify-content: center; background: var(--accent); color: var(--on-accent); animation: pop 320ms var(--ease-out); }
  .paired b { font-size: 18px; font-weight: 600; }
  .paired p { font-size: 14px; color: var(--mute); margin-bottom: 10px; }
  .two-way { margin-bottom: 16px; }
  .or { display: flex; align-items: center; gap: 10px; margin: 16px 0; color: var(--mute); font-size: 12.5px; font-weight: 600; }
  .or::before, .or::after { content: ''; flex: 1; height: 1px; background: var(--line); }
  .code-row { display: flex; gap: 8px; align-items: flex-start; }
  .code { flex: 1; height: auto; min-height: 84px; padding: 12px 14px; resize: none; font: 500 13px/1.4 ui-monospace, Menlo, monospace; word-break: break-all; }
  @keyframes pop { from { transform: scale(.9); opacity: 0; } }
  @media (prefers-reduced-motion: reduce) { .paired .ok { animation: fade var(--dur-fade) ease; } }
</style>
