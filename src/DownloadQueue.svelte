<script lang="ts" module>
  export type QueueFilter = 'all' | 'active' | 'ready';
</script>

<script lang="ts">
  import MobileDownloadRow from './MobileDownloadRow.svelte';
  import type { Download, DownloadCommand, RuntimePlatform } from './downloads';

  let {
    items, count, selectedId, compact, featured, filter, query, loading, error, busyIds, platform,
    onFilter, onClearSearch, onSelect, onCommand, onComplete,
  }: {
    items: Download[];
    count: number;
    selectedId: string | undefined;
    compact: boolean;
    featured: boolean;
    filter: QueueFilter;
    query: string;
    loading: boolean;
    error: string;
    busyIds: Set<string>;
    platform: RuntimePlatform | undefined;
    onFilter: (key: QueueFilter) => void;
    onClearSearch: () => void;
    onSelect: (item: Download) => void;
    onCommand: (command: DownloadCommand, item: Download) => void;
    onComplete: (item: Download) => void;
  } = $props();

  const filters = [{ key: 'all', label: 'All' }, { key: 'active', label: 'Active' }, { key: 'ready', label: 'Ready' }] as const;
  let waiting = $derived(compact ? items.filter(item => item.state !== 'completed') : []);
  let ready = $derived(compact ? items.filter(item => item.state === 'completed') : []);
</script>

{#snippet rows(entries: Download[], label: string)}
  <ul class="phone-list transit-list" aria-label={label}>
    {#each entries as item (item.id)}
      <MobileDownloadRow {item} selected={selectedId === item.id} wide={!compact} busy={busyIds.has(item.id)}
        {platform} {onSelect} {onCommand} {onComplete} />
    {/each}
  </ul>
{/snippet}

<section class="panel queue transit-queue" aria-label="Downloads">
  <div class="queue-head">
    <h2>Downloads</h2>
    <div class="queue-filters" role="group" aria-label="Filter downloads">
      {#each filters as option (option.key)}
        <button type="button" aria-pressed={filter === option.key} onclick={() => onFilter(option.key)}>{option.label}</button>
      {/each}
    </div>
  </div>

  {#if loading}
    <div class="transit-empty" role="status"><p>Loading downloads…</p></div>
  {:else if items.length}
    {#if compact}
      {#if waiting.length}<h3 class="queue-group-label">Queue</h3>{@render rows(waiting, 'Queue')}{/if}
      {#if ready.length}<h3 class="queue-group-label">Ready</h3>{@render rows(ready, 'Ready')}{/if}
    {:else}
      {@render rows(items, 'Download queue')}
    {/if}
  {:else if !error}
    <div class="transit-empty">
      {#if featured}
        <p>No other {filter === 'active' ? 'active ' : ''}downloads to show.</p>
      {:else if query.trim()}
        <h3>No matching downloads</h3>
        <button class="btn" type="button" onclick={onClearSearch}>Clear search</button>
      {:else if filter === 'ready'}
        <h3>Nothing ready yet</h3>
        <p>Completed downloads appear here.</p>
      {:else if filter === 'active'}
        <h3>No active downloads</h3>
      {:else}
        <h3>No downloads yet</h3>
        <p>Add a link to start a download.</p>
      {/if}
    </div>
  {/if}

  {#if !loading && count > 0}
    <footer class="queue-footer">{count} {count === 1 ? 'download' : 'downloads'}</footer>
  {/if}
</section>
