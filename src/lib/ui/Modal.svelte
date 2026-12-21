<!--
  Modal dialog on bits-ui (focus trap, Escape, outside click, scroll lock). On phones pass `page`
  to show it as a full-screen page with a Back button instead of a centred card.
  `busy` keeps it open and disables its close buttons while work is in flight.
  `dismissOutside={false}` keeps it open on an outside click, for a card that fills its own window.
  Motion is CSS transitions: bits-ui keeps the dialog mounted while `data-ending-style` plays the
  exit, and a reopen part-way reverses from where it is.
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
      {#snippet child({ props })}<div {...props} class="overlay" class:scrim={dismissOutside && !busy} class:raised></div>{/snippet}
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
  .overlay { position: fixed; inset: 0; z-index: 70; background: var(--scrim); transition: opacity var(--dur-modal) var(--ease-out); }
  /* While it closes, clicks go through to the page behind (bits-ui sets pointer-events inline). */
  .overlay[data-ending-style] { opacity: 0; pointer-events: none !important; }
  @starting-style { .overlay { opacity: 0; } }
  .modal { position: fixed; z-index: 71; left: 50%; top: 50%; transform: translate(-50%, -50%); width: min(460px, calc(100vw - 32px)); max-height: calc(100vh - 48px); overflow: auto; overflow-x: hidden; border-radius: 22px; background: var(--sheet); box-shadow: var(--e4); padding: var(--space-6); transition: opacity var(--dur-modal) var(--ease-out), transform var(--dur-modal) var(--ease-out); }
  /* Centred, so it scales from the centre; never from nothing. */
  .modal[data-ending-style] { opacity: 0; transform: translate(-50%, -50%) scale(.97); pointer-events: none !important; }
  @starting-style { .modal { opacity: 0; transform: translate(-50%, -50%) scale(.97); } }
  [data-size='sm'] { width: min(400px, calc(100vw - 32px)); }
  [data-size='lg'] { width: min(520px, calc(100vw - 32px)); }
  .overlay.raised { z-index: 80; }
  .modal.raised { z-index: 81; }
  .head { display: flex; align-items: center; gap: var(--space-3); margin-bottom: 6px; }
  .title { flex: 1; font-size: 20px; font-weight: 600; letter-spacing: -.02em; margin: 0; }

  /* A phone page slides in from the right and back out the same way, like the Settings page. */
  .full-page { inset: 0; left: 0; top: 0; transform: none; width: auto; max-height: none; height: auto; overscroll-behavior: contain; border-radius: 0; padding: calc(env(safe-area-inset-top) + 12px) calc(var(--space-4) + env(safe-area-inset-right)) calc(24px + var(--keyboard-inset, 0px)) calc(var(--space-4) + env(safe-area-inset-left)); background: var(--bg); box-shadow: none; transition: transform var(--dur-drawer) var(--ease-drawer); }
  .full-page[data-ending-style] { opacity: 1; transform: translateX(100%); }
  @starting-style { .full-page { opacity: 1; transform: translateX(100%); } }
  .full-page .head { gap: 10px; margin-bottom: 0; }
  .full-page .title { flex: none; font-size: 22px; }
  /* Opened or closed from the keyboard (⌘N, Escape, Enter): at once. */
  :global(:root[data-keyed]) .overlay, :global(:root[data-keyed]) .modal { transition: none; }
  @media (prefers-reduced-motion: reduce) {
    .modal, .full-page { transition: opacity var(--dur-fade) ease; }
    .modal[data-ending-style], .full-page[data-ending-style] { opacity: 0; transform: translate(-50%, -50%); }
    .full-page[data-ending-style] { transform: none; }
    @starting-style { .modal { opacity: 0; transform: translate(-50%, -50%); } .full-page { opacity: 0; transform: none; } }
  }
</style>
