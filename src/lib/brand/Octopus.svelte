<script lang="ts">
  // The app and preview share the same mascot. Its clear lenses show the tile underneath.
  let { size = 32, variant = 'app', label }: { size?: number; variant?: 'app' | 'glyph'; label?: string } = $props();
</script>

<span class="octopus" class:glyph={variant === 'glyph'} style:width={`${size}px`} style:height={`${size}px`}
  role={label ? 'img' : undefined} aria-label={label} aria-hidden={label ? undefined : 'true'}></span>

<style>
  .octopus { display: block; flex: none; }
  .octopus:not(.glyph) {
    background: var(--brand) url('../../../design/brand/app-mascot.svg') center / contain no-repeat;
    border-radius: 23%;
  }
  .glyph {
    background: currentColor;
    mask: url('../../../design/brand/tray-icon.svg') center / contain no-repeat;
  }
</style>
