<!--
  Short status message at the bottom, with an optional action such as Undo. It rises in and sinks
  out with Sonner's 400 ms ease, and glides (instead of jumping) when `bottom` lifts it over a bar.
-->
<script lang="ts">
  import Button from './Button.svelte';
  import { IconAlert, IconCheck } from '$lib/icons';
  import { rise } from './motion';

  let { message, kind = 'success', action, bottom, onHold }: {
    message: string;
    kind?: 'success' | 'error';
    action?: { label: string; run: () => void };
    /** Lift it above something docked at the bottom (the dock or a selection bar). */
    bottom?: string;
    /** Called with true while a pointer or focus rests on it, so its timer can wait. */
    onHold?: (on: boolean) => void;
  } = $props();
  let pointer = false, focus = false;
  const report = () => onHold?.(pointer || focus);
  // Removed under the pointer (Undo pressed): pointerleave never comes, so let go here.
  $effect(() => () => onHold?.(false));
</script>

<div class="toast" class:error={kind === 'error'} role="status" style:--bottom={bottom} transition:rise|global={{ x: '-50%' }}
  onpointerenter={() => { pointer = true; report(); }} onpointerleave={() => { pointer = false; report(); }}
  onfocusin={() => { focus = true; report(); }} onfocusout={() => { focus = false; report(); }}>
  <span class="icon">{#if kind === 'error'}<IconAlert size={18} />{:else}<IconCheck size={18} />{/if}</span>
  <span class="message">{message}</span>
  {#if action}<Button variant="on-chrome" size="sm" onclick={action.run}>{action.label}</Button>{/if}
</div>

<style>
  .toast { position: fixed; z-index: 85; left: 50%; bottom: 28px; transform: translateX(-50%); display: flex; align-items: center; gap: var(--space-3); min-height: 52px; width: max-content; max-width: min(92vw, 480px); padding: var(--space-2) var(--space-2) var(--space-2) var(--space-4); border-radius: 26px; background: var(--chrome); color: var(--on-chrome); box-shadow: var(--e3); font-weight: 500; font-size: 14px; translate: 0 calc(28px - var(--bottom, 28px)); transition: translate var(--dur-toast) var(--ease-toast); }
  .icon { color: var(--accent); flex: none; display: flex; }
  .error .icon { color: color-mix(in srgb, var(--danger) 70%, var(--on-chrome)); }
  .message { flex: 1; min-width: 0; padding-right: var(--space-2); overflow-wrap: anywhere; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; overflow: hidden; }
  @media (prefers-reduced-motion: reduce) { .toast { transition: none; } }
</style>
