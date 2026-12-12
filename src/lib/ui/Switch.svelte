<!-- On/off switch. Name it with `labelledby` (the id of the row's text) or `label`. -->
<script lang="ts">
  let { checked, onchange, labelledby, label, disabled = false }: {
    checked: boolean;
    onchange: (next: boolean) => void;
    labelledby?: string;
    label?: string;
    disabled?: boolean;
  } = $props();
</script>

<button type="button" class="switch" role="switch" aria-checked={checked} aria-labelledby={labelledby} aria-label={label}
  {disabled} onclick={() => onchange(!checked)}></button>

<style>
  .switch { position: relative; width: 44px; height: 26px; border-radius: 13px; flex: none; background: var(--fill-2); transition: background-color 160ms ease; }
  .switch[aria-checked='true'] { background: var(--ink); }
  .switch::after { content: ''; position: absolute; top: 3px; left: 3px; width: 20px; height: 20px; border-radius: 10px; background: var(--bg); box-shadow: 0 1px 3px rgba(0, 0, 0, .25); transition: transform 160ms var(--ease-out); }
  .switch[aria-checked='true']::after { transform: translateX(18px); }
</style>
