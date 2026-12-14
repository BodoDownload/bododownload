import { benchmarks } from '../benchmarks';

export function GET() {
  const metrics = new Set<string>();
  const runs: Record<string, number>[] = [];
  const labels: string[][] = [];
  for (const [id, tests] of Object.entries(benchmarks)) {
    const os = id === 'idm' ? 'Windows 11' : 'macOS 27.2';
    for (const test of tests) {
      const clients = { BodoDownload: test.BodoDownload, [id.toUpperCase()]: test.rival };
      for (const [client, counters] of Object.entries(clients)) {
        const scope = client === 'IDM' || test.desktop ? 'desktop' : 'engine';
        for (let i = 0; i < test.runs; i++) {
          labels.push([os, scope, test.label, test.detail, client, String(i + 1)]);
          const values: Record<string, number> = {};
          for (const [key, samples] of Object.entries(counters)) {
            if (!samples) continue;
            metrics.add(key);
            values[key] = samples[i];
          }
          runs.push(values);
        }
      }
    }
  }
  const rows = [['platform', 'scope', 'scenario', 'settings', 'client', 'trial', ...metrics].join(',')];
  runs.forEach((run, i) => {
    const columns = labels[i].map(v => `"${v.replaceAll('"', '""')}"`);
    rows.push([...columns, ...Array.from(metrics, key => run[key] ?? '')].join(','));
  });
  return new Response(rows.join('\r\n') + '\r\n', { headers: { 'Content-Type': 'text/csv' } });
}
