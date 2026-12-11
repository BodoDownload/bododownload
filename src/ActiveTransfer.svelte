<script lang="ts">
  import { Pause } from '@lucide/svelte';
  import { coverage, eta, progress, units, type Download } from './downloads';
  import { pausableStates, rateLabel, stateLabels } from './transfer-ui';

  let { item, busy, compact, onSelect, onPause }: {
    item: Download;
    busy: boolean;
    compact: boolean;
    onSelect: (item: Download) => void;
    onPause: (item: Download) => void;
  } = $props();

  const segments = 24;
  let percent = $derived(progress(item));
  let cells = $derived(coverage(item, segments));
  let remaining = $derived(item.state === 'downloading' ? eta(item) : '');
</script>

<section class="transit-activity" aria-label="Current transfer">
  <div class="transit-activity-head">
    <div class="transit-active-file">
      <span class="transit-state">{stateLabels[item.state] ?? item.state}</span>
      <button type="button" class="transit-filename" aria-haspopup={compact ? 'dialog' : undefined}
        title={item.fileName} onclick={() => onSelect(item)}>{item.fileName}</button>
    </div>
    <div class="transit-activity-controls">
      {#if item.state === 'downloading' && item.speedBps > 0}
        <div class="transit-rate num">
          <strong>{rateLabel(item.speedBps)}</strong>
          {#if remaining}<small>About {remaining}</small>{/if}
        </div>
      {/if}
      {#if pausableStates.has(item.state)}
        <button class="btn icon-only transit-pause" type="button" onclick={() => onPause(item)} disabled={busy}
          aria-label={'Pause ' + item.fileName} title="Pause download"><Pause size={17} aria-hidden="true" /></button>
      {/if}
    </div>
  </div>
  {#if cells.length && percent !== null}
    <div class="transit-coverage" role="progressbar" aria-label={'Bytes received for ' + item.fileName} aria-valuenow={percent}>
      {#each cells as cell}<span class:received={cell === 'received'}></span>{/each}
    </div>
  {/if}
  <div class="transit-amount num">
    <span>{units(item.bytesWritten)}{item.totalBytes !== null ? ' of ' + units(item.totalBytes) : ' received'}</span>
    {#if percent !== null}<span>{percent}%</span>{/if}
  </div>
</section>

<style>
  .transit-activity-head, .transit-activity-controls, .transit-amount { display: flex; align-items: center; gap: .625rem; }
  .transit-activity-head, .transit-amount { justify-content: space-between; }
  .transit-active-file { min-width: 0; }
  .transit-state { display: block; }
  .transit-filename { display: block; width: 100%; border: 0; padding: 0; background: transparent; text-align: start; overflow-wrap: anywhere; }
  .transit-rate { flex: none; text-align: end; }
  .transit-rate strong, .transit-rate small { display: block; }
  .transit-coverage { display: grid; grid-template-columns: repeat(24, minmax(0, 1fr)); }
  .transit-coverage span { min-width: 0; }
</style>
