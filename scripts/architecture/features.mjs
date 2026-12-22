// Use Cargo's test targets for the installed app. A feature may share a test
// with another feature whenever a workflow crosses their boundary.
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { checkPackages, metadata } from './layers.mjs';

const root = fileURLToPath(new URL('../..', import.meta.url));
const manifest = 'crates/slint-app/Cargo.toml';
export const features = new Map([
  ['queue', ['queue', 'recovery', 'refresh_link', 'quit', 'quit_refused', 'queue_actions', 'queue_selection', 'context_menu', 'file_row', 'viewport']],
  ['links', ['automation', 'automation_motion', 'quit']],
  ['schedule', ['schedule', 'automation']],
  ['settings', ['settings', 'schedule', 'motion']],
  ['flow', ['flow_catalog', 'flow_layout', 'motion', 'transitions', 'visual']],
]);

const cliFeatures = new Map([['cli', ['cli']]]);

export function missingTests(targets, groups = features) {
  const available = new Set(targets.filter(t => t.kind.includes('test')).map(t => t.name));
  const expected = new Set([...groups.values()].flat());
  return [...expected].filter(t => !available.has(t)).map(t => `Missing native test target ${t}`)
    .concat([...available].filter(t => !expected.has(t)).map(t => `Assign test target ${t} to a feature`));
}

if (import.meta.main) {
  const [task, name] = process.argv.slice(2);
  const names = [...features.keys(), ...cliFeatures.keys()];
  if (task === 'check') {
    const [app] = metadata(manifest);
    const workspace = metadata('Cargo.toml');
    const cli = workspace.find(pkg => pkg.name === 'bododownload-cli');
    const problems = [...checkPackages([...workspace, app]), ...missingTests(app.targets),
      ...missingTests(cli.targets, cliFeatures)];
    if (problems.length) throw new Error(problems.join('\n'));
    console.log(`Checked Cargo layers and ${names.length} native test groups.`);
  } else if (task === 'test' && names.includes(name)) {
    const args = cliFeatures.has(name) ? ['test', '--locked', '-p', 'bododownload-cli']
      : ['test', '--manifest-path', manifest, '--locked', '--features', 'production,gallery',
        '--lib', ...features.get(name).flatMap(t => ['--test', t])];
    const result = spawnSync('cargo', args, { cwd: root, stdio: 'inherit' });
    if (result.error) throw result.error;
    process.exitCode = result.status ?? 1;
  } else {
    throw new Error(`Choose a native feature with pnpm test:feature ${names.join('|')}`);
  }
}
