<!--
  Modal dialog on bits-ui (focus trap, Escape, outside click, scroll lock). On phones pass `page`
  to show it as a full-screen page with a Back button instead of a centred card.
  `busy` keeps it open and disables its close buttons while work is in flight.
  `dismissOutside={false}` keeps it open on an outside click, for a card that fills its own window.
-->
<script lang="ts">
  import { Dialog } from 'bits-ui';
  import type { Snippet } from 'svelte';
  import IconButton from './IconButton.svelte';
  import { IconBack, IconClose } from '$lib/icons';

  let {
    open = $bindable(false), title, page = false, closable = true, busy = false, raised = false, size = 'md', dismissOutside = true,
    onOpenAutoFocus, onCloseAutoFocus, children,
  }: {
    open?: boolean;
    title: string;
    page?: boolean;
    /** Show a close button in the corner of the card. Pages always have Back. */
    closable?: boolean;
    busy?: boolean;
    /** Above the settings drawer (dialogs opened from Settings). */
    raised?: boolean;
    /** sm 400 px · md 460 px · lg 520 px */
    size?: 'sm' | 'md' | 'lg';
    /** Close on a click outside the card. Off for a card that fills its own window. */
    dismissOutside?: boolean;
    onOpenAutoFocus?: (event: Event) => void;
    onCloseAutoFocus?: (event: Event) => void;
    children: Snippet;
  } = $props();

  const keepWhileBusy = (event: Event) => { if (busy) event.preventDefault(); };
</script>

<Dialog.Root bind:open>
  <Dialog.Portal>
    <Dialog.Overlay>
      {#snippet child({ props })}<div {...props} class="overlay" class:raised></div>{/snippet}
    </Dialog.Overlay>
    <Dialog.Content {onOpenAutoFocus} {onCloseAutoFocus} onEscapeKeydown={keepWhileBusy} onInteractOutside={(event) => { if (busy || !dismissOutside) event.preventDefault(); }}>
      {#snippet child({ props })}
        <div {...props} class="modal" data-size={size} class:full-page={page} class:raised>
          <div class="head">
            {#if page}
              <Dialog.Close disabled={busy}>{#snippet child({ props })}<IconButton {...props} label="Back" tip={false} variant="soft" size="lg"><IconBack size={22} /></IconButton>{/snippet}</Dialog.Close>
            {/if}
            <Dialog.Title>{#snippet child({ props })}<h2 {...props} class="title">{title}</h2>{/snippet}</Dialog.Title>
            {#if closable && !page}
              <Dialog.Close disabled={busy}>{#snippet child({ props })}<IconButton {...props} label="Close" tip={false} variant="soft"><IconClose size={18} /></IconButton>{/snippet}</Dialog.Close>
            {/if}
          </div>
          {@render children()}
        </div>
      {/snippet}
    </Dialog.Content>
  </Dialog.Portal>
</Dialog.Root>

<style>
  .overlay { position: fixed; inset: 0; z-index: 70; background: var(--scrim); }
  .modal { position: fixed; z-index: 71; left: 50%; top: 50%; transform: translate(-50%, -50%); width: min(460px, calc(100vw - 32px)); max-height: calc(100vh - 48px); overflow: auto; overflow-x: hidden; border-radius: 22px; background: var(--sheet); box-shadow: var(--e4); padding: var(--space-6); animation: modal-in 200ms var(--ease-out); }
  [data-size='sm'] { width: min(400px, calc(100vw - 32px)); }
  [data-size='lg'] { width: min(520px, calc(100vw - 32px)); }
  .overlay.raised { z-index: 80; }
  .modal.raised { z-index: 81; }
  @keyframes modal-in { from { opacity: 0; transform: translate(-50%, -50%) scale(.97); } }
  .head { display: flex; align-items: center; gap: var(--space-3); margin-bottom: 6px; }
  .title { flex: 1; font-size: 20px; font-weight: 600; letter-spacing: -.02em; margin: 0; }

  .full-page { inset: 0; left: 0; top: 0; transform: none; width: auto; max-height: none; height: auto; overscroll-behavior: contain; border-radius: 0; padding: calc(env(safe-area-inset-top) + 12px) calc(var(--space-4) + env(safe-area-inset-right)) calc(24px + var(--keyboard-inset, 0px)) calc(var(--space-4) + env(safe-area-inset-left)); background: var(--bg); box-shadow: none; animation: page-in var(--dur-drawer) var(--ease-drawer); }
  .full-page .head { gap: 10px; margin-bottom: 0; }
  .full-page .title { flex: none; font-size: 22px; }
  @keyframes page-in { from { transform: translateX(100%); } }
  @media (prefers-reduced-motion: reduce) { .modal, .full-page { animation: fade 150ms ease; } }
  @keyframes fade { from { opacity: 0; } }
</style>
