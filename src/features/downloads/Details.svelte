<script lang="ts">
  import Button from '$lib/ui/Button.svelte';
  import IconButton from '$lib/ui/IconButton.svelte';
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
    <Button disabled={busy} onclick={() => onCommand('pause', item)}><IconPause size={16} />Pause</Button>
  {:else if item.state === 'paused'}
    <Button variant="primary" disabled={busy} onclick={() => onCommand('resume', item)}><IconPlay size={16} />Resume</Button>
  {:else if item.state === 'failed'}
    <Button variant="primary" disabled={busy} onclick={() => onCommand('resume', item)}><IconRetry size={16} />Retry</Button>
  {:else if item.state === 'completed'}
    <Button variant="primary" disabled={busy} onclick={() => onReveal(item)}>
      {#if platform === 'android'}<IconSave size={16} />Save to Files…{:else}<IconFolder size={16} />Show in folder{/if}
    </Button>
  {/if}
  {#if onFreshLink && (item.state === 'failed' || item.state === 'paused')}
    <IconButton label="Use a fresh link" variant="soft" size="lg" disabled={busy} onclick={() => onFreshLink(item)}><IconLink size={18} /></IconButton>
  {/if}
  <IconButton label="Copy link" variant="soft" size="lg" onclick={() => onCopy(item)}><IconCopy size={18} /></IconButton>
  {#if cancellable}
    <IconButton label="Delete download" tip="Delete" variant="danger" size="lg" disabled={busy} onclick={() => onCancel(item)}><IconTrash size={18} /></IconButton>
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

<style>
  /* Details */
  .dsec { display: flex; flex-direction: column; gap: 10px; }
  .dsec h3 { font-size: 12px; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; color: var(--mute); }
  .dfile { display: flex; align-items: center; gap: 14px; }
  .dfile b { font-size: 16px; font-weight: 600; overflow-wrap: anywhere; }
  .state-pill { display: inline-flex; align-items: center; height: 22px; padding: 0 9px; border-radius: 11px; font-size: 12px; font-weight: 600; background: var(--fill); margin-top: 6px; }
  .state-pill.failed { background: var(--danger-tint); color: var(--danger-ink); }
  .state-pill.completed { background: color-mix(in srgb, var(--accent) 40%, transparent); }
  .byte-grid { display: grid; grid-template-columns: repeat(42, minmax(0, 1fr)); gap: 2px; }
  .byte-grid span { height: 12px; border-radius: 2px; background: var(--fill-2); }
  .byte-grid .received { background: var(--ink); }
  .byte-grid .writing { background: var(--accent); }
  .legend { display: flex; gap: 12px; font-size: 12px; color: var(--mute); }
  .legend i { display: inline-block; width: 9px; height: 9px; border-radius: 3px; margin-right: 5px; background: var(--fill-2); vertical-align: -1px; }
  .legend .received { background: var(--ink); }
  .legend .writing { background: var(--accent); }
  dl.facts { display: grid; grid-template-columns: auto 1fr; gap: 8px 16px; margin: 0; font-size: 13.5px; }
  dl.facts dt { color: var(--mute); }
  dl.facts dd { margin: 0; text-align: right; font-weight: 600; overflow-wrap: anywhere; font-variant-numeric: tabular-nums; }
  .daction { display: flex; gap: 8px; flex-wrap: wrap; }
</style>
