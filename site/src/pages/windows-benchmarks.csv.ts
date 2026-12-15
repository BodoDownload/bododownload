import data from '../../benchmarks/windows-preview.json';
import latest from '../../benchmarks/windows-bodo-mister.json';

function originalSession(app: string) {
  return app === 'BodoDownload' || app === 'IDM' ? 1 : 2;
}

export function GET() {
  const transfers = [data, latest].flatMap(series =>
    (['local', 'internet'] as const).flatMap(test => {
      const { runs, bytes } = series[test];
      return runs.map(run => ({
        session: series === latest ? 3 : originalSession(run.app),
        test, bytes, ...run,
        MiBPerSecond: bytes / 1024 ** 2 / run.seconds,
        averageCores: run.cpuSeconds / run.seconds,
      }));
    }));
  const rows: Record<string, number | string>[] = [
    ...transfers, ...data.idle.map(row => ({ session: originalSession(row.app), ...row })),
  ];
  const columns = [...new Set(rows.flatMap(row => Object.keys(row)))];
  const csv = [columns, ...rows.map(row => columns.map(key => row[key] ?? ''))]
    .map(row => row.join(',')).join('\r\n');
  return new Response(csv + '\r\n', { headers: { 'Content-Type': 'text/csv' } });
}
