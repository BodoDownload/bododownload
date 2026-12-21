<script lang="ts">
  import { IconButton } from '$lib/ui';
  import { IconSelectAll, IconDeselectAll } from '$lib/icons';

  let { allSelected, count, onclick }: {
    allSelected: boolean;
    count?: number;
    onclick: () => void;
  } = $props();

  let label = $derived(allSelected ? 'Deselect all' : 'Select all');
  let Icon = $derived(allSelected ? IconDeselectAll : IconSelectAll);
</script>

{#if count === undefined}
  <IconButton {label} variant="soft" {onclick}><Icon size={18} /></IconButton>
{:else}
  <button type="button" class="count" aria-label={label} data-tip={label} {onclick}>
    <Icon size={18} />{count}
  </button>
{/if}

<style>
  .count { display: flex; align-items: center; gap: var(--space-2); padding: 0 10px; font-weight: 600; font-variant-numeric: tabular-nums; height: 44px; border-radius: var(--r-full); }
  @media (hover: hover) and (pointer: fine) { .count:hover { background: color-mix(in srgb, var(--on-chrome) 12%, transparent); } }
</style>
