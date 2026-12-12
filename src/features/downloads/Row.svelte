<script lang="ts">
  import KindTile from '$features/downloads/KindTile.svelte';
  import MidName from '$features/downloads/MidName.svelte';
  import { IconAlert, IconClock, IconFolder, IconGauge, IconLink, IconPause, IconPlay, IconRetry, IconSave } from '$lib/icons';
  import { isActive, kindOf, linkExpired, middleTruncate, secondsLeft, timeLeft } from '$lib/format/flow';
  import { progress, sourceHost, units, type Download, type RuntimePlatform } from '$lib/api/downloads';
  import { rateLabel, stateLabels } from '$lib/format/transfer';

  let { item, platform, selected = false, selecting = false, busy = false, landed = false, compact = false,
    onToggle, onActivate, onCommand, onReveal, onMenu, onFreshLink }: {
    item: Download;
    platform: RuntimePlatform | undefined;
    selected?: boolean;
    selecting?: boolean;
    busy?: boolean;
    landed?: boolean;
    compact?: boolean;
    onToggle: (item: Download, event: MouseEvent) => void;
    onActivate: (item: Download, event: MouseEvent) => void;
    onCommand: (command: 'pause' | 'resume', item: Download) => void;
    onReveal: (item: Download) => void;
    onFreshLink?: (item: Download) => void;
    onMenu: (item: Download, event: MouseEvent) => void;
  } = $props();

  let kind = $derived(kindOf(item.fileName));
  let percent = $derived(progress(item));
  let active = $derived(isActive(item.state));
  let stopped = $derived(item.state === 'paused' || item.state === 'failed');
  let showFill = $derived((active || stopped) && percent !== null);
  let left = $derived(timeLeft(secondsLeft(item)));
  let host = $derived(sourceHost(item.url));
  let size = $derived(item.totalBytes !== null ? units(item.totalBytes) : '');
  let amount = $derived(item.totalBytes !== null ? units(item.bytesWritten) + ' / ' + units(item.totalBytes) : units(item.bytesWritten));
  let leftShort = $derived(left === 'under a minute' ? '<1 min' : left.replace('about ', '~'));
</script>

<div class="row {item.state}" class:selected class:selecting class:landed data-download-id={item.id}
  role="group" aria-label={item.fileName + ', ' + stateLabels[item.state]}
  oncontextmenu={(event) => { event.preventDefault(); onMenu(item, event); }}>
  {#if showFill}
    <span class="fill" class:stripe={stopped} style:width={percent + '%'} style:background={`var(--k-${kind})`} style:--k={`var(--k-${kind})`}></span>
  {/if}

  <KindTile fileName={item.fileName} onFill={showFill} checked={selected} onToggle={(event) => onToggle(item, event)} />

  <button type="button" class="main" onclick={(event) => onActivate(item, event)} title={item.fileName}>
    <span class="name"><MidName name={item.fileName} /></span>
    <span class="meta">
      {#if item.state === 'downloading' && compact}
        {#if item.speedBps > 0}<span><IconGauge size={14} />{rateLabel(item.speedBps)}</span>{/if}
        {#if left}<span><IconClock size={14} />{leftShort}</span>{/if}
      {:else if item.state === 'downloading'}
        <span>{amount}</span>
        {#if item.speedBps > 0}<span><IconGauge size={14} />{rateLabel(item.speedBps)}</span>{/if}
        {#if left}<span><IconClock size={14} />{left}</span>{/if}
      {:else if item.state === 'preparing'}
        <span>{host} · checking the link…</span>
      {:else if item.state === 'retrying'}
        <span class="why"><IconAlert size={14} /><span>{item.error ?? 'Waiting to retry'}</span></span>
      {:else if item.state === 'pausing'}
        <span>Pausing…</span>
      {:else if item.state === 'verifying' || item.state === 'finalizing'}
        <span>{stateLabels[item.state]}…</span><span>{amount}</span>
      {:else if item.state === 'paused'}
        <span><IconPause size={13} />{percent !== null ? percent + '%' : 'Paused'}</span><span>{amount}</span>
      {:else if item.state === 'failed' && linkExpired(item)}
        <span class="why"><IconAlert size={14} /><span>Link expired. Paste a fresh one.</span></span>
      {:else if item.state === 'failed'}
        <span class="why"><IconAlert size={14} /><span>{item.error ?? 'The download stopped.'}</span></span>
      {:else if item.state === 'queued'}
        <span>{size || 'Size unknown'}</span><span>{host}</span>
      {:else if item.state === 'completed'}
        <span>{size || units(item.bytesWritten)}</span><span>{host}</span>
      {:else}
        <span>Canceled</span><span>{host}</span>
      {/if}
    </span>
  </button>

  {#if active && percent !== null}<span class="pct">{percent}%</span>{/if}

  <span class="actions">
    {#if item.state === 'paused'}
      <button type="button" class="ib big ink" data-tip="Resume" aria-label={'Resume ' + item.fileName} disabled={busy}
        onclick={() => onCommand('resume', item)}><IconPlay size={20} /></button>
    {:else if item.state === 'failed' && linkExpired(item) && onFreshLink}
      <button type="button" class="ib big ink" data-tip="Paste a fresh link" aria-label={'Paste a fresh link for ' + item.fileName} disabled={busy}
        onclick={() => onFreshLink(item)}><IconLink size={20} /></button>
    {:else if item.state === 'failed'}
      <button type="button" class="ib big ink" data-tip="Retry" aria-label={'Retry ' + item.fileName} disabled={busy}
        onclick={() => onCommand('resume', item)}><IconRetry size={20} /></button>
    {:else if active || item.state === 'queued'}
      {#if item.state !== 'pausing' && item.state !== 'finalizing' && item.state !== 'verifying'}
        <button type="button" class="ib" data-tip="Pause" aria-label={'Pause ' + item.fileName} disabled={busy}
          onclick={() => onCommand('pause', item)}><IconPause size={18} /></button>
      {/if}
    {:else if item.state === 'completed'}
      {#if platform === 'android'}
        <button type="button" class="ib soft" data-tip="Save to Files" aria-label={'Save a copy of ' + item.fileName} disabled={busy}
          onclick={() => onReveal(item)}><IconSave size={18} /></button>
      {:else}
        <button type="button" class="ib soft" data-tip="Show in folder" aria-label={'Show ' + item.fileName + ' in folder'} disabled={busy}
          onclick={() => onReveal(item)}><IconFolder size={18} /></button>
      {/if}
    {/if}
  </span>
</div>

<style>
  .main { text-align: left; }
  .main:focus-visible { outline-offset: 4px; }
</style>
