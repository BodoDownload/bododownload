<script lang="ts">
  import {
    eta, fileType, progress, units, type Download, type DownloadCommand, type RuntimePlatform,
  } from './downloads';
  import { completedAction, primaryAction, rateLabel, stateLabels } from './transfer-ui';

  let {
    item, selected, wide, busy, platform, onSelect, onCommand, onComplete,
  }: {
    item: Download;
    selected: boolean;
    wide: boolean;
    busy: boolean;
    platform: RuntimePlatform | undefined;
    onSelect: (item: Download) => void;
    onCommand: (command: DownloadCommand, item: Download) => void;
    onComplete: (item: Download) => void;
  } = $props();

  let action = $derived(primaryAction(item.state));
  let finished = $derived(item.state === 'completed' ? completedAction(platform) : undefined);
  let percent = $derived(progress(item));
  let showProgress = $derived(item.state === 'downloading' && percent !== null);
  let status = $derived(item.state === 'completed' && platform === 'android' ? 'Downloaded'
    : item.state === 'failed' && item.bytesWritten > 0 ? 'Interrupted'
    : stateLabels[item.state] ?? item.state);
  let amount = $derived(item.state === 'completed' || (item.state === 'queued' && item.bytesWritten === 0)
    ? item.totalBytes !== null ? units(item.totalBytes) : ''
    : item.totalBytes !== null ? units(item.bytesWritten) + ' of ' + units(item.totalBytes)
    : item.bytesWritten > 0 ? units(item.bytesWritten) : '');
  let remaining = $derived(item.state === 'downloading' ? eta(item) : '');
</script>

<li class="phone-transfer transit-row" data-download-id={item.id} class:wide class:selected={wide && selected}>
  <button class="phone-transfer-title" type="button" aria-haspopup={wide ? undefined : 'dialog'}
    aria-pressed={wide ? selected : undefined} onclick={() => onSelect(item)}>
    <span class="phone-file" aria-hidden="true">{fileType(item.fileName)}</span>
    <span class="phone-transfer-body">
      <span class="phone-filename">{item.fileName}</span>
      <span class="phone-transfer-meta">
        <span class="phone-status {item.state}">{status}</span>
        {#if amount}<span class="phone-amount num">{amount}</span>{/if}
        {#if item.state === 'completed' && platform === 'android'}
          <span class="phone-location">In app storage</span>
        {:else if wide && remaining}
          <span class="phone-location num">About {remaining}</span>
        {/if}
      </span>
      {#if item.state === 'failed' && item.error}
        <span class="phone-transfer-error">{item.error}</span>
      {/if}
      {#if showProgress}
        <span class="phone-transfer-progress">
          <span class="phone-progress-track" aria-hidden="true">
            <span class="phone-progress-fill" style:transform={'scaleX(' + ((percent ?? 0) / 100) + ')'}></span>
          </span>
          <span class="phone-transfer-rate num">{item.speedBps > 0 ? rateLabel(item.speedBps) : percent + '%'}</span>
        </span>
      {/if}
    </span>
  </button>

  {#if action}
    <button class="phone-action" class:labeled={item.state === 'failed'} type="button" disabled={busy} onclick={() => onCommand(action.command, item)}
      aria-label={action.label + ' ' + item.fileName} title={action.label}>
      {#if item.state === 'failed'}{action.label}{:else}<action.icon size={17} aria-hidden="true" />{/if}
    </button>
  {:else if finished}
    <button class="phone-action labeled" type="button" disabled={busy} onclick={() => onComplete(item)}
      aria-label={finished.label + ' · ' + item.fileName} title={finished.label}>{finished.label}</button>
  {/if}
</li>
