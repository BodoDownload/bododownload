<script lang="ts">
  import { KIND_ICON } from '$lib/icons';
  import Checkbox from '$lib/ui/Checkbox.svelte';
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
    <span class="tile-check"><Checkbox {checked} size="md" label={'Select ' + fileName} onToggle={(event) => onToggle?.(event)} /></span>
  {/if}
</span>
