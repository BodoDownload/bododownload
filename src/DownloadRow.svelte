<script lang="ts">
  import { eta, fileType, progress, sourceHost, units, type Download, type DownloadCommand, type RuntimePlatform } from './downloads';
  import { completedAction, primaryAction, rateLabel } from './transfer-ui';
  import DownloadStatus from './DownloadStatus.svelte';

  let {
    item, selected, busy, platform, onSelect, onCommand, onComplete,
  }: {
    item: Download;
    selected: boolean;
    busy: boolean;
    platform: RuntimePlatform | undefined;
    onSelect: (item: Download) => void;
    onCommand: (command: DownloadCommand, item: Download) => void;
    onComplete: (item: Download) => void;
  } = $props();

  let action = $derived(primaryAction(item.state));
  let completed = $derived(item.state === 'completed' ? completedAction(platform) : undefined);
  let percent = $derived(progress(item));
  let remaining = $derived(eta(item));
</script>

<li class="transfer cols" class:selected>
  <div class="transfer-main">
    <span class="filetype" aria-hidden="true">{fileType(item.fileName)}</span>
    <div class="file-text">
      <button class="filename" type="button" title={item.fileName}
        aria-pressed={selected}
        onclick={() => onSelect(item)}>{item.fileName}</button>
      <span class="file-sub">{sourceHost(item.url)}{item.totalBytes !== null ? ' · ' + units(item.totalBytes) : ''}</span>
    </div>
  </div>
  <div class="progress-col">
    <div class="progress-caption"><DownloadStatus state={item.state} /><span class="num">{percent === null ? '' : percent + '%'}</span></div>
    <div class="track" role="progressbar" aria-label={'Progress for ' + item.fileName} aria-valuenow={percent ?? undefined}>
      <span class="fill {item.state}" style:width={percent === null ? '0%' : percent + '%'}></span>
    </div>
  </div>
  <div class="speed-col num" class:idle={!item.speedBps}>{item.speedBps ? rateLabel(item.speedBps) : '—'}{#if remaining}<span>{remaining}</span>{/if}</div>
  {#if action}
    <button class="btn icon-only row-action" type="button" disabled={busy} onclick={() => onCommand(action.command, item)}
      aria-label={action.label + ' ' + item.fileName} title={action.label}><action.icon size={16} aria-hidden="true" /></button>
  {:else if completed}
    <button class="btn icon-only row-action" type="button" disabled={busy} onclick={() => onComplete(item)}
      aria-label={completed.label + ' · ' + item.fileName} title={completed.label}><completed.icon size={16} aria-hidden="true" /></button>
  {:else}
    <span></span>
  {/if}
</li>
