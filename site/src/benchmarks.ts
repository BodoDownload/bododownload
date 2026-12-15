export function median(values: number[], runs: number) {
  if (!runs || values.length !== runs || !values.every(v => Number.isFinite(v) && v >= 0)) {
    throw new Error('Missing or invalid benchmark measurements');
  }
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  return runs % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
}

// Only call out a lead over the next best result. Close results still show the measured difference.
export function advantage(values: number[], higher = false) {
  const [winner, runnerUp] = values.map((_, i) => i)
    .sort((a, b) => higher ? values[b] - values[a] : values[a] - values[b]);
  const baseline = values[runnerUp];
  if (!baseline) return null;
  const difference = 100 * Math.abs(values[winner] - baseline) / baseline;
  if (!difference) return null;
  const percent = Number(difference.toFixed(1)) || '<0.1';
  return { winner, percent, close: difference <= 5 };
}
