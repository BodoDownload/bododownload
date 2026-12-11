<script lang="ts">
  import { Copy, X } from '@lucide/svelte';
  import { coverage, eta, fileType, progress, sourceHost, units, type Download, type DownloadCommand, type RuntimePlatform } from './downloads';
  import { completedAction, primaryAction, rateLabel } from './transfer-ui';
  import DownloadStatus from './DownloadStatus.svelte';

  let { item, busy, platform, onCommand, onComplete, onCopy, onCancel }: {
    item: Download | undefined;
    busy: boolean;
    platform: RuntimePlatform | undefined;
    onCommand: (command: DownloadCommand, item: Download) => void;
    onComplete: (item: Download) => void;
    onCopy: (item: Download) => void;
    onCancel: (item: Download) => void;
  } = $props();
</script>

{#if item}
  {@const current = item}
  {@const action = primaryAction(current.state)}
  {@const completed = current.state === 'completed' ? completedAction(platform) : undefined}
  {@const percent = progress(current)}
  {@const cells = coverage(current)}
  {@const remaining = eta(current)}
  <div class="inspect-body">
    <div class="selected-file">
      <span class="filetype" aria-hidden="true">{fileType(current.fileName)}</span>
      <div>
        <p class="selected-name">{current.fileName}</p>
        <DownloadStatus state={current.state} badge />
      </div>
    </div>

    {#if current.error}<p class="error-note">{current.error}</p>{/if}

    <div class="inspect-actions">
      {#if action}
        <button class="btn" type="button" disabled={busy} onclick={() => onCommand(action.command, current)}>
          <action.icon size={15} aria-hidden="true" /> {action.label}
        </button>
      {/if}

      {#if completed}
        <button class="btn" type="button" disabled={busy} onclick={() => onComplete(current)}>
          <completed.icon size={15} aria-hidden="true" /> {completed.label}
        </button>
      {/if}

      <button class="btn icon-only" type="button" onclick={() => onCopy(current)} title="Copy link" aria-label="Copy link"><Copy size={15} aria-hidden="true" /></button>
      {#if !['completed', 'canceled', 'pausing', 'finalizing'].includes(current.state)}
        <button class="btn icon-only" type="button" disabled={busy} onclick={() => onCancel(current)} title="Cancel download" aria-label="Cancel download"><X size={15} aria-hidden="true" /></button>
      {/if}
    </div>

    <section class="section" aria-label="Byte coverage">
      <div class="between">
        <h3>Byte coverage</h3>
        {#if percent !== null}<data class="num" value={percent}>{percent}%</data>{/if}
      </div>
      <p class="detail-copy num">
        {units(current.bytesWritten)}{current.totalBytes !== null ? ' of ' + units(current.totalBytes) : ''} received
      </p>

      {#if cells.length}
        <div class="byte-grid" role="img" aria-label={percent + '% of the file received, mapped by byte offset'}>
          {#each cells as cell}<span class={cell}></span>{/each}
        </div>
        <div class="byte-labels num"><span>0 B</span><span>{units(current.totalBytes ?? 0)}</span></div>
        <div class="legend" aria-hidden="true">
          <span><i class="swatch received"></i>Received</span>
          {#if current.state === 'downloading'}<span><i class="swatch writing"></i>In progress</span>{/if}
          <span><i class="swatch"></i>Remaining</span>
        </div>
      {:else if current.totalBytes === null}
        <p class="detail-copy">The file size is unavailable.</p>
      {/if}
    </section>

    <section class="section">
      <h3>Transfer</h3>
      <dl class="facts">
        <dt>Request mode</dt><dd>{current.segments.length > 1 ? 'Parallel ranges' : current.bytesWritten > 0 ? 'Single request' : '—'}</dd>
        <dt>Active requests</dt><dd class="num">{current.connections}</dd>
        <dt>Speed</dt><dd class="num">{current.speedBps ? rateLabel(current.speedBps) : '—'}</dd>
        {#if remaining}<dt class="compact-eta">Time remaining</dt><dd class="compact-eta num">{remaining}</dd>{/if}
      </dl>
    </section>

    <section class="section">
      <h3>File</h3>
      <dl class="facts">
        <dt>Source</dt><dd>{sourceHost(current.url)}</dd>
        <dt>Destination</dt><dd>{platform === 'android' ? 'App storage' : current.directory}</dd>
      </dl>
    </section>
  </div>
{:else}
  <div class="empty small"><div><h3>No download selected</h3><p>Select a file to see its transfer details.</p></div></div>
{/if}
