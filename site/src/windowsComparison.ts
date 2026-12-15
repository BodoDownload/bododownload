import data from '../benchmarks/windows-preview.json';
import { median } from './benchmarks';

const MiB = 1024 ** 2;
const apps = ['BodoDownload', 'IDM'] as const;
type Transfer = typeof data.internet.runs[number];
type Idle = typeof data.idle[number];
type Unit = 's' | 'MiB' | 'MiB/s' | 'count';
export type Metric = { label: string; unit: Unit; values: number[] };

const ioBytes = (r: Transfer) => r.readBytes + r.writeBytes;
const mean = (values: number[]) => values.reduce((sum, value) => sum + value, 0) / values.length;
const relative = ({ values: [bodo, idm] }: Metric) => 100 * (bodo / idm - 1);
const meanChange = (rows: Metric[]) => mean(rows.map(relative));

function metric<T extends { app: string }>(
  samples: T[], runs: number, label: string, unit: Unit, read: (sample: T) => number,
): Metric {
  const values = apps.map(app => median(samples.filter(row => row.app === app).map(read), runs));
  return { label, unit, values };
}

function transfer(test: typeof data.internet) {
  const { runs, bytes } = test;
  const rates = runs.map(r => ({ ...r, speed: bytes / MiB / r.seconds }));
  const pairs = Array.from({ length: 6 }, (_, i) =>
    apps.map(app => {
      const pair = rates.filter(row => row.app === app && row.pair === i + 1);
      if (pair.length !== 1 || !Number.isFinite(pair[0].speed) || pair[0].speed <= 0)
        throw new Error('Expected one completed download per app in each pair');
      return pair[0];
    }));
  const pairedSpeeds: Metric[] = pairs.map((pair, i) => ({
    label: 'Run ' + (i + 1),
    unit: 'MiB/s',
    values: pair.map(r => r.speed),
  }));
  const measure = (label: string, unit: Unit, read: (row: Transfer) => number) =>
    metric(runs, 6, label, unit, read);
  // Take the median of the six individual rates. Dividing by median time differs.
  const speed = metric(rates, 6, 'Download speed', 'MiB/s', r => r.speed);
  const time = measure('Download time', 's', r => r.seconds);
  const cpu = measure('CPU time', 's', r => r.cpuSeconds);
  const memory = measure('Peak private memory', 'MiB', r => r.peakPrivateMiB);
  const ram = measure('Peak resident RAM', 'MiB', r => r.peakResidentMiB);
  const io = measure('Total data read and written', 'MiB', r => ioBytes(r) / MiB);
  const rows = [
    cpu,
    measure('User CPU time', 's', r => r.userSeconds),
    measure('Kernel CPU time', 's', r => r.kernelSeconds),
    memory, ram,
    measure('Increase in private memory', 'MiB', r => r.addedPrivateMiB),
    measure('Read operations', 'count', r => r.readOps),
    measure('Write operations', 'count', r => r.writeOps),
    measure('Data read', 'MiB', r => r.readBytes / MiB),
    measure('Data written', 'MiB', r => r.writeBytes / MiB),
    io,
  ];
  return { speed, time, cpu, memory, ram, io, rows, pairedSpeeds, pairs };
}

function idle(test: string) {
  const samples = data.idle.filter(row => row.test === test);
  const measure = (label: string, unit: Unit, read: (row: Idle) => number) =>
    metric(samples, 1, label, unit, read);
  return [
    measure('Private memory', 'MiB', r => r.privateMiB),
    measure('Resident RAM', 'MiB', r => r.residentMiB),
    measure('CPU time', 's', r => r.cpuSeconds),
  ];
}

const local = transfer(data.local);
const web = transfer(data.internet);
const resting = idle('fiveMinutes');

// Compare each pair against IDM, including losses. Group correlated counters
// before averaging so a category does not gain weight by having extra rows.
const transfers = [...web.pairs, ...local.pairs];
function reduction(read: (row: Transfer) => number) {
  return mean(transfers.map(([bodo, idm]) => {
    const baseline = read(idm);
    if (!(baseline > 0)) throw new Error('Expected a positive IDM baseline');
    return 100 * (1 - read(bodo) / baseline);
  }));
}
export const categories = [
  { label: 'Download speed', gain: meanChange([...web.pairedSpeeds, ...local.pairedSpeeds]) },
  { label: 'CPU time', gain: reduction(r => r.cpuSeconds) },
  { label: 'Memory', gain: mean([
    reduction(r => r.peakResidentMiB), reduction(r => r.peakPrivateMiB),
    -relative(resting[0]), -relative(resting[1]),
  ]) },
  { label: 'App I/O', gain: reduction(ioBytes) },
];
export const overallGain = mean(categories.map(category => category.gain)).toFixed(1);
export const cpuSaved = (-relative(web.cpu)).toFixed(1);
export const averageCores = metric(data.internet.runs, 6, 'Cores', 'count', r => r.cpuSeconds / r.seconds)
  .values.map(n => n.toFixed(2));
export const highlights = [
  { ...web.time, label: 'Internet download time' },
  { ...local.time, label: 'Local download time' },
  { ...web.cpu, label: 'Internet CPU time' },
  { ...local.cpu, label: 'Local CPU time' },
  { ...web.io, label: 'App I/O online' },
  { ...local.io, label: 'App I/O locally' },
  { ...web.ram, label: 'Peak RAM online' },
  { ...web.memory, label: 'Peak private memory online' },
  { ...resting[1], label: 'Idle RAM' },
  { ...resting[0], label: 'Idle private memory' },
];
export const speeds = [
  { ...web.speed, label: 'Median internet speed' },
  { ...local.speed, label: 'Median local speed' },
];
export const speedTrials = [
  { label: `Internet · 797.4 MiB · ${meanChange(web.pairedSpeeds).toFixed(1)}% better on average`, rows: web.pairedSpeeds },
  { label: `Local · 512 MiB · ${meanChange(local.pairedSpeeds).toFixed(1)}% better on average`, rows: local.pairedSpeeds },
];
export const measurements = [
  { label: 'Internet download · 797.4 MiB', rows: [web.time, ...web.rows] },
  { label: 'Local download · 512 MiB', rows: [
    local.time,
    metric(data.local.runs, 6, 'First request to finish', 's', r => r.requestSeconds),
    ...local.rows,
  ] },
  { label: 'Idle after local downloads · 12 seconds', rows: idle('afterLocal') },
  { label: 'Idle after internet downloads · 12 seconds', rows: idle('afterInternet') },
  { label: 'Idle after internet downloads · 5 minutes', rows: resting },
];
