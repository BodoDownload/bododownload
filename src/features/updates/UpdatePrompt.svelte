<script lang="ts">
  import { onMount } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { Button, Modal, ModalFooter, ModalText } from '$lib/ui';

  type Offer = {
    version: string;
    required: boolean;
    action: 'download' | 'store' | 'restart';
  };

  let { open = $bindable(false), transferring, notify }: {
    open?: boolean;
    transferring: boolean;
    notify: (message: string, kind: 'success' | 'error', action?: { label: string; run: () => void }) => void;
  } = $props();

  let offer = $state<Offer>();
  let busy = $state(false);
  let error = $state('');

  export function dismissFromBack() {
    if (!offer?.required && !busy) open = false;
  }

  async function accept(update: Offer) {
    if (busy) return;
    busy = true;
    error = '';
    try {
      await invoke('accept_update', { version: update.version });
      if (!update.required) open = false;
    } catch (reason) {
      const message = typeof reason === 'string' ? reason : 'Couldn’t open the update. Please try again.';
      if (open) error = message;
      else notify(message, 'error');
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    let mounted = true;
    let nextCheck = 0;
    const interval = 6 * 60 * 60 * 1000;
    async function check() {
      if (Date.now() < nextCheck || busy) return;
      nextCheck = Date.now() + interval;
      try {
        const update = await invoke<Offer | null>('check_for_update');
        if (!mounted) return;
        if (!update) {
          offer = undefined;
          open = false;
          return;
        }
        if (offer?.version === update.version && offer.required === update.required && offer.action === update.action) return;
        error = '';
        offer = update;
        if (update.action === 'restart' && !update.required) {
          open = false;
          notify('BodoDownload ' + update.version + ' will install the next time you open the app.', 'success',
            transferring ? undefined : { label: 'Restart now', run: () => void accept(update) });
        } else {
          open = true;
        }
      } catch {
        // A failed check should never block startup. Retry on a later resume.
        nextCheck = Date.now() + 15 * 60 * 1000;
      }
    }
    const resume = () => { if (!document.hidden) void check(); };
    void check();
    const timer = setInterval(() => void check(), interval);
    document.addEventListener('visibilitychange', resume);
    return () => {
      mounted = false;
      clearInterval(timer);
      document.removeEventListener('visibilitychange', resume);
    };
  });
</script>

{#if offer}
  {@const update = offer}
  {@const waiting = update.action === 'restart' && transferring}
  <Modal bind:open raised closable={false} busy={busy || update.required}
    title={update.required ? 'Update required' : 'Update available'}>
    <ModalText description>
      {#if update.action === 'restart'}
        BodoDownload {update.version} is ready.
        {#if waiting}
          Your downloads are still running. Once they finish, restart the app to continue.
        {:else}
          Restart the app to finish installing the update.
        {/if}
      {:else}
        {#if update.required}
          Update to BodoDownload {update.version} to keep using the app.
        {:else}
          BodoDownload {update.version} is available.
        {/if}
        {#if update.action === 'store'}
          Open the store to install it.
        {:else}
          Download the installer, then open it to update.
        {/if}
      {/if}
    </ModalText>
    {#if error}<div role="alert"><ModalText>{error}</ModalText></div>{/if}
    <ModalFooter>
      {#if !update.required}
        <Button disabled={busy} onclick={dismissFromBack}>Later</Button>
      {/if}
      <Button variant="primary" disabled={busy || waiting} onclick={() => void accept(update)}>
        {update.action === 'restart' ? 'Restart now' : update.action === 'store' ? 'Open store' : 'Download update'}
      </Button>
    </ModalFooter>
  </Modal>
{/if}
