<script lang="ts">
  import { encode } from 'uqr';

  let { text, size = 232 }: { text: string; size?: number } = $props();

  // One path of 1×1 squares; the white quiet zone comes from the tile around it.
  let qr = $derived(encode(text, { ecc: 'M', border: 0 }));
  let path = $derived(qr.data.flatMap((row, y) => row.map((on, x) => (on ? `M${x} ${y}h1v1h-1z` : ''))).join(''));
</script>

<span class="qr" style:width={size + 'px'} style:height={size + 'px'}>
  <svg viewBox={`0 0 ${qr.size} ${qr.size}`} shape-rendering="crispEdges" role="img" aria-label="Pairing code">
    <path d={path} fill="#111110" /> <!-- design-lint: allow QR codes scan best as black on white -->
  </svg>
</span>

<style>
  .qr { display: block; padding: 14px; border-radius: 22px; background: #fff; box-shadow: var(--e1); flex: none; } /* design-lint: allow QR codes scan best as black on white */
  svg { display: block; width: 100%; height: 100%; }
</style>
