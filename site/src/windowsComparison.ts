import data from '../benchmarks/windows-preview.json';
import { median } from './benchmarks';

const MiB = 1024 ** 2;
const apps = ['BodoDownload', 'IDM'] as const;
type Transfer = typeof data.internet.runs[number];
type Idle = typeof data.idle[number];
type Unit = 's' | 'MiB' | 'MiB/s' | 'count';
export type Metric = { label: string; unit: Unit; values: number[] };

function metric<T extends { app: string }>(
  samples: T[], runs: number, label: string, unit: Unit, read: (sample: T) => number,
): Metric {
  const values = apps.map(app => median(samples.filter(row => row.app === app).map(read), runs));
  return { label, unit, values };
}

function transfer(test: typeof data.internet) {
  const { runs, bytes } = test;
  for (const app of apps) {
    const pairs = runs.filter(row => row.app === app).map(row => row.pair);
    if (pairs.join() !== '1,2,3,4,5,6') throw new Error('Expected six paired downloads per app');
  }
  const measure = (label: string, unit: Unit, read: (row: Transfer) => number) =>
    metric(runs, 6, label, unit, read);
  // Take the median of the six individual rates. Dividing by median time differs.
  const speed = measure('Download speed', 'MiB/s', r => bytes / MiB / r.seconds);
  const time = measure('Download time', 's', r => r.seconds);
  const cpu = measure('CPU time', 's', r => r.cpuSeconds);
  const memory = measure('Peak private memory', 'MiB', r => r.peakPrivateMiB);
  const ram = measure('Peak resident RAM', 'MiB', r => r.peakResidentMiB);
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
  ];
  return { speed, time, cpu, memory, ram, rows };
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
const relative = ({ values: [bodo, idm] }: Metric) => 100 * (bodo / idm - 1);
export const timeSaved = (-relative(web.time)).toFixed(1);
export const speedGain = relative(web.speed).toFixed(1);
export const cpuSaved = (-relative(web.cpu)).toFixed(1);
export const averageCores = metric(data.internet.runs, 6, 'Cores', 'count', r => r.cpuSeconds / r.seconds)
  .values.map(n => n.toFixed(2));
const internetPairs = data.internet.runs.filter(r => r.app === 'BodoDownload');
export const firstFinishes = internetPairs.filter(r => data.internet.runs.some(
  other => other.app === 'IDM' && other.pair === r.pair && other.seconds > r.seconds,
)).length;
export const highlights = [
  { ...local.time, label: 'Local download' },
  { ...web.time, label: 'Internet download' },
  { ...web.cpu, label: 'Internet CPU time' },
  { ...web.memory, label: 'Internet peak private memory' },
  { ...web.ram, label: 'Internet peak resident RAM' },
  { ...resting[0], label: 'Idle private memory' },
  { ...resting[1], label: 'Idle resident RAM' },
];
export const speeds = [
  { ...local.speed, label: 'Local download speed' },
  { ...web.speed, label: 'Internet download speed' },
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
