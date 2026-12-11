<script lang="ts">
  import { onMount } from 'svelte';

  let { values }: { values: number[] } = $props();
  let chart: HTMLCanvasElement;

  function paint() {
    if (!chart) return;
    const width = chart.clientWidth;
    const height = chart.clientHeight;
    if (!width || !height) return;
    const ratio = Math.min(3, window.devicePixelRatio || 1);
    chart.width = Math.round(width * ratio);
    chart.height = Math.round(height * ratio);
    const context = chart.getContext('2d');
    if (!context) return;
    context.scale(ratio, ratio);
    const color = getComputedStyle(chart);
    const accent = color.getPropertyValue('--accent').trim();
    const line = color.getPropertyValue('--line').trim();
    const valuesWithBaseline = values.length > 1 ? values : [0, values[0] ?? 0];
    const peak = Math.max(1, ...valuesWithBaseline) * 1.16;

    context.strokeStyle = line;
    for (const fraction of [.12, .5, .9]) {
      const y = Math.round(height * fraction) + .5;
      context.beginPath();
      context.moveTo(0, y);
      context.lineTo(width, y);
      context.stroke();
    }

    context.beginPath();
    valuesWithBaseline.forEach((value, index) => {
      const x = 1 + (width - 2) * index / (valuesWithBaseline.length - 1);
      const y = height - 3 - (height - 6) * value / peak;
      if (index === 0) context.moveTo(x, y);
      else context.lineTo(x, y);
    });
    context.strokeStyle = accent;
    context.lineWidth = 1.6;
    context.lineJoin = 'round';
    context.stroke();
    context.lineTo(width - 1, height);
    context.lineTo(1, height);
    context.closePath();
    context.globalAlpha = .09;
    context.fillStyle = accent;
    context.fill();
  }

  $effect(() => {
    values;
    paint();
  });

  onMount(() => {
    const observer = new ResizeObserver(paint);
    observer.observe(chart);
    return () => observer.disconnect();
  });
</script>

<div class="history" role="img" aria-label="Aggregate download speed over recent samples">
  <canvas bind:this={chart} aria-hidden="true"></canvas>
  <div class="history-caption" aria-hidden="true"><span>30 sec ago</span><span>Now</span></div>
</div>
