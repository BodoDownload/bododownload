<script lang="ts">
  import { KIND_ICON, IconCheck, IconMinus } from '$lib/icons';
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

<span class="tile" class:on-fill={onFill} style:background={onFill || checked === true ? undefined : `var(--k-${kind})`}>
  <span class="kind-icon"><Icon size={size} stroke={1.8} /></span>
  {#if checked !== undefined}
    <button type="button" class="cb" class:on={checked === true} class:mix={checked === 'mixed'}
      role="checkbox" aria-checked={checked} aria-label={'Select ' + fileName}
      onclick={(event) => { event.stopPropagation(); onToggle?.(event); }}>
      {#if checked === true}<IconCheck size={14} stroke={3} />{:else if checked === 'mixed'}<IconMinus size={14} stroke={3} />{/if}
    </button>
  {/if}
</span>
