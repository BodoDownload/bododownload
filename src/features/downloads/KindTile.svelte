<script lang="ts">
  import { KIND_ICON } from '$lib/icons';
  import { Checkbox } from '$lib/ui';
  import { kindOf } from '$lib/format/flow';

  let { fileName, onFill = false, size = 22, checked, onToggle }: {
    fileName: string;
    onFill?: boolean;
    size?: number;
    /** undefined: not selectable. Otherwise the checkbox state shown on hover or in select mode. */
    checked?: boolean | 'mixed';
    onToggle?: (event: MouseEvent) => void;
  } = $props();

  let kind = $derived(kindOf(fileName));
  let Icon = $derived(KIND_ICON[kind]);
</script>

<span class="tile" class:on-fill={onFill} class:selectable={checked !== undefined} class:marked={!!checked} style:--kind={`var(--k-${kind})`}>
  <span class="kind-icon"><Icon size={size} stroke={1.8} /></span>
  {#if checked !== undefined}
    <button type="button" class="tile-check" data-no-drag-select role="checkbox" aria-checked={checked}
      aria-label={(checked === true ? 'Deselect ' : 'Select ') + fileName}
      onclick={(event) => { event.stopPropagation(); onToggle?.(event); }}>
      <span class="empty"><Checkbox checked={false} size="md" /></span>
      <span class="marked"><Checkbox checked={checked === 'mixed' ? 'mixed' : true} size="md" /></span>
    </button>
  {/if}
</span>
