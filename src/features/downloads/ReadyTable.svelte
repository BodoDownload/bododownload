<script lang="ts">
  import { Button, Chip, IconButton, Stat } from '$lib/ui';
  import MidName from '$features/downloads/MidName.svelte';
  import KindTile from '$features/downloads/KindTile.svelte';
  import { IconFolder, IconSave, IconSearch, IconSortDown, IconSortUp, IconClose, KIND_ICON } from '$lib/icons';
  import { KIND_LABEL, kindOf, finishedText } from '$lib/format/flow';
  import { sourceHost, units, type Download, isPhone, type RuntimePlatform } from '$lib/api/downloads';
  import type { Kind } from '$lib/design/theme';

  type SortKey = 'name' | 'kind' | 'size' | 'from' | 'finished';

  let { items, platform, selectedIds, busyIds, query = $bindable(''), onToggle, onActivate, onReveal, onMenu }: {
    items: Download[];
    platform: RuntimePlatform | undefined;
    selectedIds: Set<string>;
    busyIds: Set<string>;
    query?: string;
    onToggle: (item: Download, event: MouseEvent) => void;
    onActivate: (item: Download, event: MouseEvent) => void;
    onReveal: (item: Download) => void;
    onMenu: (item: Download, event: MouseEvent) => void;
  } = $props();

  let sort = $state<SortKey>('finished');
  let ascending = $state(false);
  let kinds = $state<Kind[]>([]);

  let counts = $derived.by(() => {
    const map = new Map<Kind, number>();
    for (const item of items) map.set(kindOf(item.fileName), (map.get(kindOf(item.fileName)) ?? 0) + 1);
    return [...map.entries()].sort((a, b) => b[1] - a[1]);
  });
  let total = $derived(items.reduce((sum, item) => sum + (item.totalBytes ?? item.bytesWritten), 0));
  let rows = $derived.by(() => {
    const needle = query.trim().toLowerCase();
    const list = items.filter(item => (!kinds.length || kinds.includes(kindOf(item.fileName)))
      && (!needle || item.fileName.toLowerCase().includes(needle) || sourceHost(item.url).toLowerCase().includes(needle)
        || item.directory.toLowerCase().includes(needle)));
    const key = (item: Download): string | number => sort === 'size' ? (item.totalBytes ?? item.bytesWritten)
      : sort === 'finished' ? (item.completedAtMs ?? 0)
      : sort === 'kind' ? KIND_LABEL[kindOf(item.fileName)] : sort === 'from' ? sourceHost(item.url) : item.fileName.toLowerCase();
    return [...list].sort((a, b) => {
      const x = key(a), y = key(b);
      const order = typeof x === 'number' && typeof y === 'number' ? x - y : String(x).localeCompare(String(y));
      return ascending ? order : -order;
    });
  });

  // Shift-click and Select all should use exactly the rows painted below.
  export function visibleItems() { return rows; }

  function sortBy(key: SortKey) {
    if (sort === key) ascending = !ascending;
    else { sort = key; ascending = key !== 'size' && key !== 'finished'; }
  }

  function toggleKind(kind: Kind) {
    kinds = kinds.includes(kind) ? kinds.filter(value => value !== kind) : [...kinds, kind];
  }

  const COLUMNS: [SortKey, string][] = [['name', 'Name'], ['kind', 'Kind'], ['size', 'Size'], ['from', 'From'], ['finished', 'Finished']];
</script>

<div class="ready-head">
  <div style="flex: 1; min-width: 240px">
    <h1>Ready</h1>
    <p>{items.length} {items.length === 1 ? 'file' : 'files'} · {units(total)}</p>
  </div>
  <label class="search">
    <IconSearch size={16} />
    <input type="search" bind:value={query} placeholder="Search files" aria-label="Search finished files" autocomplete="off">
  </label>
</div>

{#if counts.length > 1}
  <div class="ready-tools" role="group" aria-label="Filter by kind">
    <Chip strong pressed={kinds.length === 0} onclick={() => (kinds = [])}>All {items.length}</Chip>
    {#each counts as [kind, count] (kind)}
      {@const Icon = KIND_ICON[kind]}
      <Chip pressed={kinds.includes(kind)} aria-label={KIND_LABEL[kind] + ', ' + count} tip={KIND_LABEL[kind]} onclick={() => toggleKind(kind)}>
        <span class="mini-tile" style:background={`var(--k-${kind})`}><Icon size={13} /></span>{count}
      </Chip>
    {/each}
    {#if kinds.length}<Stat>{rows.length} / {items.length}</Stat>{/if}
  </div>
{/if}

<div class="table" role="table" aria-label="Finished files">
  <div class="thead" role="row">
      {#each COLUMNS as [key, label] (key)}
      <span role="columnheader" aria-sort={sort === key ? (ascending ? 'ascending' : 'descending') : 'none'}>
        <button type="button" data-sorted={sort === key ? (ascending ? 'ascending' : 'descending') : undefined} onclick={() => sortBy(key)}>
          {label}
          {#if sort === key}{#if ascending}<IconSortUp size={14} />{:else}<IconSortDown size={14} />{/if}{/if}
        </button>
      </span>
    {/each}
    <span role="columnheader" class="sr-only">Actions</span>
  </div>
  {#each rows as item (item.id)}
    {@const kind = kindOf(item.fileName)}
    <!-- svelte-ignore a11y_interactive_supports_focus -->
    <div class="trow" class:selected={selectedIds.has(item.id)} role="row" data-download-id={item.id}
      oncontextmenu={(event) => { event.preventDefault(); onMenu(item, event); }}>
      <span class="tname row" class:selecting={selectedIds.size > 0} class:selected={selectedIds.has(item.id)} role="cell"
        style="background: none; box-shadow: none; min-height: 0; padding: 0; border-radius: 0; overflow: visible">
        <KindTile fileName={item.fileName} size={19} checked={selectedIds.has(item.id)} onToggle={(event) => onToggle(item, event)} />
        <button type="button" style="text-align: left; min-width: 0" data-tip={item.fileName} onclick={(event) => onActivate(item, event)}>
          <b><MidName name={item.fileName} max={56} /></b><small>{isPhone(platform) ? 'App storage' : item.directory}</small>
        </button>
      </span>
      <span class="cell" role="cell">{KIND_LABEL[kind]}</span>
      <span class="cell" role="cell">{units(item.totalBytes ?? item.bytesWritten)}</span>
      <span class="cell" role="cell">{sourceHost(item.url)}</span>
      <span class="cell" role="cell" data-tip={item.completedAtMs ? new Date(item.completedAtMs).toLocaleString() : undefined}>{finishedText(item.completedAtMs)}</span>
      <span class="actions" role="cell">
        {#if isPhone(platform)}
          <IconButton label={'Save a copy of ' + item.fileName} tip="Save to Files" variant="soft" disabled={busyIds.has(item.id)} onclick={() => onReveal(item)}><IconSave size={18} /></IconButton>
        {:else}
          <IconButton label={'Show ' + item.fileName + ' in folder'} tip="Show in folder" variant="soft" disabled={busyIds.has(item.id)} onclick={() => onReveal(item)}><IconFolder size={18} /></IconButton>
        {/if}
      </span>
    </div>
  {:else}
    <div class="empty">
      <h2>{items.length ? 'Nothing matches' : 'Nothing finished yet'}</h2>
      {#if items.length}
        <Button onclick={() => { kinds = []; query = ''; }}><IconClose size={16} />Show everything</Button>
      {:else}
        <p>Finished files show up here.</p>
      {/if}
    </div>
  {/each}
</div>

<style>
  .mini-tile { width: 20px; height: 20px; border-radius: 6px; display: inline-flex; align-items: center; justify-content: center; color: color-mix(in srgb, var(--ink) 88%, transparent); }

  /* Ready table */
  .ready-head { display: flex; align-items: flex-end; gap: 16px; flex-wrap: wrap; }
  .ready-head h1 { font-size: 40px; font-weight: 600; letter-spacing: -.04em; }
  .ready-head p { color: var(--ink-2); font-size: 14px; font-variant-numeric: tabular-nums; }
  .ready-tools { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .search { display: flex; align-items: center; gap: 8px; height: 40px; padding: 0 14px; border-radius: 20px; background: var(--surface); box-shadow: var(--e1); min-width: 240px; color: var(--mute); }
  .search input { border: 0; background: transparent; flex: 1; min-width: 0; height: 100%; padding: 0; color: var(--ink); }
  .search input:focus { outline: none; }
  .search:focus-within { box-shadow: 0 0 0 2px var(--ink); }
  .table { border-radius: var(--r-xl); background: var(--surface); box-shadow: var(--e1); overflow: hidden; }
  .table { container-type: inline-size; }
  .thead, .trow { display: grid; grid-template-columns: minmax(0, 1fr) 110px 90px 170px 130px 92px; align-items: center; gap: 12px; padding: 0 14px 0 18px; }

  /* The kind tile already shows the kind. Give the name room before squeezing it. */
  @container (max-width: 960px) {
    .thead, .trow { grid-template-columns: minmax(0, 1fr) 110px 90px 130px 92px; }
    .thead > :nth-child(4), .trow > :nth-child(4) { display: none; }
  }
  @container (max-width: 780px) {
    .thead, .trow { grid-template-columns: minmax(0, 1fr) 90px 130px 92px; }
    .thead > :nth-child(2), .trow > :nth-child(2) { display: none; }
  }
  .thead { height: 44px; border-bottom: 1px solid var(--line); }
  .thead [role='columnheader'] { align-self: stretch; }
  .thead button { display: flex; width: 100%; height: 100%; align-items: center; gap: 4px; font-size: 12px; font-weight: 600; color: var(--mute); }
  .thead button[data-sorted] { color: var(--ink); }
  .trow { min-height: 64px; border-bottom: 1px solid var(--line); user-select: none; }
  .trow:last-child { border-bottom: 0; }
  .trow.selected { background: var(--selection); }
  .trow.selected .tname small, .trow.selected .cell { color: var(--selection-secondary); }
  .trow .tname { display: flex; align-items: center; gap: 14px; min-width: 0; }
  .trow .tname :global(.tile) { width: 38px; height: 38px; border-radius: 10px; }
  .trow .tname b { display: block; font-size: 14.5px; font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .trow .tname small { display: block; font-size: 12px; color: var(--mute); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .trow .cell { font-size: 13.5px; color: var(--ink-2); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; font-variant-numeric: tabular-nums; }
  .trow .actions { display: flex; gap: 6px; justify-content: flex-end; }

  /* ───────── Ready table on phones: name, size, action; kind shows in the tile, site in the meta line */
  /* In the phone layout the name cell follows the phone row: a 40 px tile and a 12 px gap. */
  :global(.phone) .trow .tname { gap: var(--space-3); }
  :global(.phone) .trow .tname :global(.tile) { width: 40px; height: 40px; }
  @media (max-width: 839px) {
    .ready-head { flex-direction: column; align-items: stretch; gap: 12px; }
    .search { min-width: 0; height: 44px; }
    .ready-tools { overflow-x: auto; flex-wrap: nowrap; scrollbar-width: none; }
    .thead, .trow { grid-template-columns: minmax(0, 1fr) 72px 44px; gap: 8px; padding: 0 10px 0 12px; }
    .thead > :nth-child(2), .thead > :nth-child(4), .thead > :nth-child(5),
    .trow > .cell:nth-child(2), .trow > .cell:nth-child(4), .trow > .cell:nth-child(5) { display: none; }
    .trow .cell { text-align: right; }
    .thead > :nth-child(3) button { justify-content: flex-end; }
  }
</style>
