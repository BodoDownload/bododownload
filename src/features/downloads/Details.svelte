<script lang="ts">
  import KindTile from '$features/downloads/KindTile.svelte';
  import { IconCopy, IconFolder, IconLink, IconPause, IconPlay, IconRetry, IconSave, IconTrash } from '$lib/icons';
  import { KIND_LABEL, kindOf, secondsLeft, timeLeft } from '$lib/format/flow';
  import { coverage, progress, sourceHost, units, type Download, type RuntimePlatform } from '$lib/api/downloads';
  import { pausableStates, rateLabel, stateLabels } from '$lib/format/transfer';

  let { item, busy, platform, onCommand, onReveal, onCopy, onCancel, onFreshLink }: {
    item: Download;
    busy: boolean;
    platform: RuntimePlatform | undefined;
    onCommand: (command: 'pause' | 'resume', item: Download) => void;
    onReveal: (item: Download) => void;
    onCopy: (item: Download) => void;
    onCancel: (item: Download) => void;
    onFreshLink?: (item: Download) => void;
  } = $props();

  let percent = $derived(progress(item));
  let cells = $derived(coverage(item));
  let left = $derived(timeLeft(secondsLeft(item)));
  let cancellable = $derived(!['completed', 'canceled', 'pausing', 'finalizing'].includes(item.state));
</script>

<div class="dfile">
  <KindTile fileName={item.fileName} />
  <div style="min-width: 0">
    <b style="overflow-wrap: anywhere">{item.fileName}</b>
    <div><span class="state-pill {item.state}">{stateLabels[item.state]}</span></div>
  </div>
</div>

{#if item.error}<p class="form-error">{item.error}</p>{/if}

<div class="daction">
  {#if pausableStates.has(item.state)}
    <button type="button" class="btn" disabled={busy} onclick={() => onCommand('pause', item)}><IconPause size={16} />Pause</button>
  {:else if item.state === 'paused'}
    <button type="button" class="btn primary" disabled={busy} onclick={() => onCommand('resume', item)}><IconPlay size={16} />Resume</button>
  {:else if item.state === 'failed'}
    <button type="button" class="btn primary" disabled={busy} onclick={() => onCommand('resume', item)}><IconRetry size={16} />Retry</button>
  {:else if item.state === 'completed'}
    <button type="button" class="btn primary" disabled={busy} onclick={() => onReveal(item)}>
      {#if platform === 'android'}<IconSave size={16} />Save to Files…{:else}<IconFolder size={16} />Show in folder{/if}
    </button>
  {/if}
  {#if onFreshLink && (item.state === 'failed' || item.state === 'paused')}
    <button type="button" class="ib soft big" aria-label="Use a fresh link" data-tip="Use a fresh link" disabled={busy} onclick={() => onFreshLink(item)}><IconLink size={18} /></button>
  {/if}
  <button type="button" class="ib soft big" aria-label="Copy link" data-tip="Copy link" onclick={() => onCopy(item)}><IconCopy size={18} /></button>
  {#if cancellable}
    <button type="button" class="ib dng big" aria-label="Delete download" data-tip="Delete" disabled={busy} onclick={() => onCancel(item)}><IconTrash size={18} /></button>
  {/if}
</div>

<section class="dsec" aria-label="Byte coverage">
  <h3>Byte coverage {#if percent !== null}<span class="num" style="float: right; letter-spacing: 0">{percent}%</span>{/if}</h3>
  <p class="num" style="font-size: 14px; color: var(--ink-2)">
    {units(item.bytesWritten)}{item.totalBytes !== null ? ' of ' + units(item.totalBytes) : ''} received
  </p>
  {#if cells.length}
    <div class="byte-grid" role="img" aria-label={percent + '% of the file received, mapped by byte offset'}>
      {#each cells as cell}<span class={cell}></span>{/each}
    </div>
    <div class="legend" aria-hidden="true">
      <span><i class="received"></i>Received</span>
      {#if item.state === 'downloading'}<span><i class="writing"></i>In progress</span>{/if}
      <span><i></i>Remaining</span>
    </div>
  {:else if item.totalBytes === null}
    <p style="font-size: 14px; color: var(--mute)">The file size is unknown.</p>
  {/if}
</section>

<section class="dsec">
  <h3>Transfer</h3>
  <dl class="facts">
    <dt>Request mode</dt><dd>{item.segments.length > 1 ? 'Parallel ranges' : item.bytesWritten > 0 ? 'Single request' : '—'}</dd>
    <dt>Active requests</dt><dd>{item.connections}</dd>
    <dt>Speed</dt><dd>{item.speedBps ? rateLabel(item.speedBps) : '—'}</dd>
    {#if left}<dt>Time left</dt><dd>{left}</dd>{/if}
  </dl>
</section>

<section class="dsec">
  <h3>File</h3>
  <dl class="facts">
    <dt>Kind</dt><dd>{KIND_LABEL[kindOf(item.fileName)]}</dd>
    <dt>From</dt><dd>{sourceHost(item.url)}</dd>
    <dt>Saved to</dt><dd>{platform === 'android' ? 'App storage' : item.directory}</dd>
  </dl>
</section>
