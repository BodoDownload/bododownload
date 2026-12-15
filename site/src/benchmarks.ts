import apps from '../benchmarks/windows-apps.json';
import windows from '../benchmarks/windows.json';
import macos from '../benchmarks/macos.json';

type Counters = Record<string, number[] | undefined> & { seconds: number[] };
type Trial = {
  label: string;
  desktop?: boolean;
  detail: string;
  BodoDownload: Counters;
} & ({ IDM: Counters } | { MDM: Counters });

const metrics = [
  ['seconds', 'Download time', 's'],
  ['requestSeconds', 'First request to finish', 's'],
  ['cpuSeconds', 'CPU time', 's'],
  ['baselineMiB', 'RAM before transfer', 'MiB'],
  ['workingSetMiB', 'Peak RAM', 'MiB'],
  ['peakRssMiB', 'Peak RAM', 'MiB'],
  ['ramGrowthMiB', 'Added RAM', 'MiB'],
  ['privateMiB', 'Peak private commit', 'MiB'],
  ['writeMiB', 'Data written', 'MiB'],
  ['readMiB', 'Data read', 'MiB'],
  ['writeOps', 'Write operations', 'count'],
  ['adapterRxMiB', 'Network received', 'MiB'],
  ['startSeconds', 'Time to first request', 's'],
  ['finishSeconds', 'Time after last send', 's'],
  ['instructions', 'CPU instructions', 'billion'],
] as const;

export function median(values: number[], runs: number) {
  if (!runs || values.length !== runs || !values.every(v => Number.isFinite(v) && v >= 0)) {
    throw new Error('Missing or invalid benchmark measurements');
  }
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  return runs % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
}

function measure(trial: Trial) {
  const a = trial.BodoDownload;
  const b = 'IDM' in trial ? trial.IDM : trial.MDM;
  const runs = a.seconds.length;
  const medians = new Map<string, [number, number]>();
  for (const key of new Set([...Object.keys(a), ...Object.keys(b)])) {
    const first = a[key], second = b[key];
    if (!first || !second) throw new Error('Unpaired measurement: ' + key);
    medians.set(key, [median(first, runs), median(second, runs)]);
  }
  const rows = metrics.flatMap(([key, label, unit]) => {
    const pair = medians.get(key);
    if (!pair) return [];
    const [bodo, other] = pair;
    const delta = other ? 100 * (bodo - other) / other : null;
    const tie = delta !== null && Math.abs(delta) <= 5;
    const difference = delta === null ? '—' : tie ? 'Within 5%'
      : Math.abs(delta).toFixed(1) + '% ' + (delta < 0 ? (unit === 'count' ? 'fewer' : 'less') : 'more');
    const values = pair.map(n => ({
      text: unit === 'count' ? n.toLocaleString('en-US')
        : unit === 'billion' ? (n / 1e9).toFixed(2) + ' bn'
        : n.toFixed(unit === 'MiB' ? 1 : 3) + ' ' + unit,
      width: (100 * n / (Math.max(bodo, other) || 1)).toFixed(2) + '%',
    }));
    return [{ label, difference, values, delta, tie }];
  });
  const [time] = rows;
  const [bodo, other] = medians.get('seconds')!;
  if (!bodo || !other) throw new Error('Zero transfer time');
  return {
    ...trial, rows, runs, rival: b,
    headline: time.tie ? 'A tie on time.' : time.difference + ' time.',
    throughput: other / bodo,
  };
}

export const benchmarks = {
  idm: [...apps, ...windows].map(measure),
  mdm: macos.map(measure),
};
