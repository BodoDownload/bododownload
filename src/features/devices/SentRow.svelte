<script lang="ts">
  import { IconButton } from '$lib/ui';
  import MidName from '$features/downloads/MidName.svelte';
  import { IconAlert, IconClose, IconGauge, IconLaptop, IconPhone } from '$lib/icons';
  import KindTile from '$features/downloads/KindTile.svelte';
  import { kindOf } from '$lib/format/flow';
  import { units } from '$lib/api/downloads';
  import { rateLabel } from '$lib/format/transfer';
  import { mobileDevice, type Sent } from '$lib/api/lan';

  let { item, compact, onDismiss }: { item: Sent; compact: boolean; onDismiss: () => void } = $props();

  const DeviceIcon = $derived(mobileDevice(item.deviceName) ? IconPhone : IconLaptop);
  let last = $derived(item.last);
  let total = $derived(last?.totalBytes ?? null);
  let percent = $derived(total ? Math.min(100, Math.floor((last!.bytesWritten / total) * 100)) : null);
  let done = $derived(last?.state === 'completed');
  let failed = $derived(item.gone || last?.state === 'failed' || last?.state === 'canceled');
  let kind = $derived(kindOf(item.fileName));
</script>

<div class="row" class:failed role="group" aria-label={item.fileName + ' on ' + item.deviceName}>
  {#if !done && !failed && percent !== null}
    <span class="fill" style:clip-path={`inset(0 ${100 - percent}% 0 0)`} style:background={`var(--k-${kind})`} style:--k={`var(--k-${kind})`}></span>
  {/if}
  <KindTile fileName={item.fileName} onFill={!done && !failed && percent !== null} />
  <span class="main" data-tip={item.fileName}>
    <span class="name"><MidName name={item.fileName} /></span>
    <span class="meta">
      {#if failed}
        <span class="why"><IconAlert size={14} /><span>{item.gone ? `${item.deviceName} no longer has it.` : last?.error ?? `Stopped on ${item.deviceName}.`}</span></span>
      {:else if done}
        <span><DeviceIcon size={14} />On {item.deviceName}</span><span>{units(last!.bytesWritten)}</span>
      {:else}
        <span><DeviceIcon size={14} />{item.deviceName}</span>
        {#if percent !== null}<span>{percent}%</span>{/if}
        {#if last?.speedBps && !compact}<span><IconGauge size={14} />{rateLabel(last.speedBps)}</span>{/if}
      {/if}
    </span>
  </span>
  <span class="actions">
    {#if done || failed}
      <IconButton label={'Remove ' + item.fileName + ' from this list'} tip="Remove from list" variant="soft" onclick={onDismiss}><IconClose size={17} /></IconButton>
    {/if}
  </span>
</div>

<style>
  .meta :global(svg) { flex: none; }
</style>
