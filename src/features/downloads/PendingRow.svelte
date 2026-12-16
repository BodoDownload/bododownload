<script lang="ts">
  import { Button, IconButton } from '$lib/ui';
  import { IconClose, IconLinkOff } from '$lib/icons';
  import { sourceHost } from '$lib/api/downloads';
  import { collapse } from '$lib/ui/motion';

  let { url, error, onRetry, onDismiss }: {
    url: string;
    error?: string;
    onRetry: () => void;
    onDismiss: () => void;
  } = $props();
</script>

<div transition:collapse|global>
  {#if error}
    <div class="row failed entering" role="alert">
      <span class="tile" style:background="var(--surface)" style:color="var(--danger-ink)"><IconLinkOff size={22} /></span>
      <span class="main">
        <span class="name" style:color="var(--danger-ink)">Couldn't add this link</span>
        <span class="meta"><span>{error}</span></span>
      </span>
      <span class="actions">
        <Button size="sm" onclick={onRetry}>Retry</Button>
        <IconButton label="Dismiss" variant="soft" onclick={onDismiss}><IconClose size={18} /></IconButton>
      </span>
    </div>
  {:else}
    <div class="row" role="status" aria-label="Reading link">
      <span class="tile shim" style:box-shadow="none"></span>
      <span class="main">
        <span class="shim" style:height="14px" style:width="58%"></span>
        <span class="meta"><span>{sourceHost(url)} · reading link…</span></span>
      </span>
    </div>
  {/if}
</div>
