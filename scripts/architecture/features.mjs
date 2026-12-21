// Use Cargo's test targets for the installed app. A feature may share a test
// with another feature whenever a workflow crosses their boundary.
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { checkPackages, metadata } from './layers.mjs';

const root = fileURLToPath(new URL('../..', import.meta.url));
const manifest = 'crates/slint-app/Cargo.toml';
export const features = new Map([
  ['queue', ['queue', 'queue_actions', 'queue_selection', 'context_menu', 'file_row', 'viewport']],
  ['links', ['automation', 'automation_motion']],
  ['schedule', ['schedule', 'automation']],
  ['settings', ['settings', 'schedule', 'motion']],
  ['flow', ['flow_catalog', 'flow_layout', 'motion', 'transitions', 'visual']],
]);

export function missingTests(targets) {
  const available = new Set(targets.filter(t => t.kind.includes('test')).map(t => t.name));
  const expected = new Set([...features.values()].flat());
  return [...expected].filter(t => !available.has(t)).map(t => `Missing native test target ${t}`)
    .concat([...available].filter(t => !expected.has(t)).map(t => `Assign test target ${t} to a feature`));
}

if (import.meta.main) {
  const [task, name] = process.argv.slice(2);
  if (task === 'check') {
    const [app] = metadata(manifest);
    const problems = [...checkPackages([...metadata('Cargo.toml'), app]), ...missingTests(app.targets)];
    if (problems.length) throw new Error(problems.join('\n'));
    console.log(`Checked Cargo layers and ${features.size} native test groups.`);
  } else if (task === 'test' && features.has(name)) {
    const args = ['test', '--manifest-path', manifest, '--locked', '--features', 'production,gallery',
      '--lib', ...features.get(name).flatMap(t => ['--test', t])];
    const result = spawnSync('cargo', args, { cwd: root, stdio: 'inherit' });
    if (result.error) throw result.error;
    process.exitCode = result.status ?? 1;
  } else {
    throw new Error(`Choose a native feature with pnpm test:feature ${[...features.keys()].join('|')}`);
  }
}
