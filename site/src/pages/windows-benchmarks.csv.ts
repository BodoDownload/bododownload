import data from '../../benchmarks/windows-preview.json';

export function GET() {
  const transfers = (['local', 'internet'] as const).flatMap(test => {
    const { runs, bytes } = data[test];
    return runs.map(run => ({
      test, bytes, ...run,
      MiBPerSecond: bytes / 1024 ** 2 / run.seconds,
      averageCores: run.cpuSeconds / run.seconds,
    }));
  });
  const rows: Record<string, number | string>[] = [...transfers, ...data.idle].map(row => ({
    session: ['BodoDownload', 'IDM'].includes(row.app) ? 1 : 2,
    ...row,
  }));
  const columns = [...new Set(rows.flatMap(row => Object.keys(row)))];
  const csv = [columns, ...rows.map(row => columns.map(key => row[key] ?? ''))]
    .map(row => row.join(',')).join('\r\n');
  return new Response(csv + '\r\n', { headers: { 'Content-Type': 'text/csv' } });
}
