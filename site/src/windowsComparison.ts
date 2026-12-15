import data from '../benchmarks/windows-preview.json';
import latest from '../benchmarks/windows-bodo-mister.json';
import { median } from './benchmarks';

const MiB = 1024 ** 2;
export const apps = ['BodoDownload', 'IDM', 'Mister', 'Chrome'] as const;
type Transfer = typeof data.internet.runs[number] & { requestSeconds?: number };
type Idle = typeof data.idle[number];
type Unit = 's' | 'MiB' | 'MiB/s' | 'count';
export type Metric<T = number | null> = { label: string; unit: Unit; values: T[] };
type Reading = Metric<number>;

const ioBytes = (r: Transfer) => r.readBytes + r.writeBytes;
const mean = (values: number[]) => values.reduce((sum, value) => sum + value, 0) / values.length;
// The first two sessions also supply the idle measurements and the paired IDM score.
const workloads = ['internet', 'local'] as const;
type Workload = typeof workloads[number];
const inLatest = (app: string) => app === 'BodoDownload' || app === 'Mister';

function orderedRuns<T extends Transfer>(runs: T[], app: string, expected: number) {
  const rows = runs.filter(r => r.app === app).sort((a, b) => a.pair - b.pair);
  if (rows.length !== expected || rows.some((r, i) =>
    r.pair !== i + 1 || !Number.isFinite(r.seconds) || r.seconds <= 0)) {
    throw new Error(`Expected ${expected} complete runs for ${app}`);
  }
  return rows;
}

function transfer(test: Workload) {
  const original = data[test];
  const updated = latest[test];
  const count = test === 'local' ? 12 : 6;
  if (original.bytes !== updated.bytes || updated.runs.length !== count * 2) {
    throw new Error('Mismatched Windows benchmark fixtures');
  }
  const byApp = apps.map(app => inLatest(app)
    ? orderedRuns(updated.runs, app, count)
    : orderedRuns(original.runs, app, 6));
  const rate = (row: Transfer) => original.bytes / MiB / row.seconds;
  const pairedSpeeds: Metric[] = Array.from({ length: count }, (_, i) => ({
    label: 'Speed · run ' + (i + 1),
    unit: 'MiB/s',
    values: byApp.map(rows => rows[i] ? rate(rows[i]) : null),
  }));
  const measure = (label: string, unit: Unit, read: (row: Transfer) => number): Reading => ({
    label, unit, values: byApp.map(rows => median(rows.map(read), rows.length)),
  });
  // Median throughput differs from file size divided by median time.
  const speed = measure('Download speed', 'MiB/s', rate);
  const time = measure('Download time', 's', r => r.seconds);
  const cpu = measure('CPU time', 's', r => r.cpuSeconds);
  const memory = measure('Peak private memory', 'MiB', r => r.peakPrivateMiB);
  const ram = measure('Peak resident RAM', 'MiB', r => r.peakResidentMiB);
  const io = measure('Total data read and written', 'MiB', r => ioBytes(r) / MiB);
  const rows = [
    ...(test === 'local' ? [measure('First request to finish', 's', r => {
      if (r.requestSeconds === undefined) {
        throw new Error('Missing local request timing');
      }
      return r.requestSeconds;
    })] : []),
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
  const wins = byApp[0].filter((r, i) => r.seconds < byApp[2][i].seconds).length;
  return { speed, time, cpu, ram, rows, pairedSpeeds, wins, count };
}

function idle(test: string) {
  const samples = data.idle.filter(row => row.test === test);
  if (samples.length !== apps.length) throw new Error('Expected one idle reading per app');
  const measure = (label: string, unit: Unit, read: (row: Idle) => number): Reading => ({
    label, unit, values: apps.map(app => median(samples.filter(r => r.app === app).map(read), 1)),
  });
  return [
    measure('Private memory', 'MiB', r => r.privateMiB),
    measure('Resident RAM', 'MiB', r => r.residentMiB),
    measure('CPU time', 's', r => r.cpuSeconds),
  ];
}

const local = transfer('local');
const web = transfer('internet');
const resting = idle('fiveMinutes');
export const headToHead = {
  local: { wins: local.wins, count: local.count },
  internet: { wins: web.wins, count: web.count },
};

// Keep the score paired with the exact BodoDownload build that ran alongside IDM.
const transfers = workloads.flatMap(test => {
  const { runs } = data[test];
  const bodo = orderedRuns(runs, 'BodoDownload', 6);
  const idm = orderedRuns(runs, 'IDM', 6);
  return bodo.map((r, i) => [r, idm[i]] as const);
});
const idleReduction = ({ values: [bodo, idm] }: Reading) => 100 * (1 - bodo / idm);
function reduction(read: (row: Transfer) => number) {
  return mean(transfers.map(([bodo, idm]) => {
    const baseline = read(idm);
    if (!(baseline > 0)) throw new Error('Expected a positive IDM baseline');
    return 100 * (1 - read(bodo) / baseline);
  }));
}
export const categories = [
  { label: 'Download speed', gain: mean(transfers.map(([bodo, idm]) => 100 * (idm.seconds / bodo.seconds - 1))) },
  { label: 'CPU time', gain: reduction(r => r.cpuSeconds) },
  { label: 'Memory', gain: mean([
    reduction(r => r.peakResidentMiB), reduction(r => r.peakPrivateMiB),
    idleReduction(resting[0]), idleReduction(resting[1]),
  ]) },
  { label: 'App I/O', gain: reduction(ioBytes) },
];
export const overallGain = mean(categories.map(category => category.gain)).toFixed(1);
export const highlights = [
  { ...web.speed, label: 'Internet speed' },
  { ...web.time, label: 'Internet download time' },
  { ...web.cpu, label: 'Internet CPU time' },
  { ...web.ram, label: 'Peak RAM online' },
  { ...resting[1], label: 'Idle RAM' },
  { ...local.speed, label: 'Local speed' },
];
export const measurements = [
  { label: 'Internet download · 797.4 MiB', rows: [web.speed, web.time, ...web.pairedSpeeds, ...web.rows] },
  { label: 'Local download · 512 MiB', rows: [local.speed, local.time, ...local.pairedSpeeds, ...local.rows] },
  { label: 'Idle after local downloads · 12 seconds', rows: idle('afterLocal') },
  { label: 'Idle after internet downloads · 12 seconds', rows: idle('afterInternet') },
  { label: 'Idle after internet downloads · 5 minutes', rows: resting },
];
