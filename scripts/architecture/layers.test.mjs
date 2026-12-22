import assert from 'node:assert/strict';
import { test } from 'node:test';
import { resolve } from 'node:path';
import { ESLint } from 'eslint';
import { dependencyProblems, escapedModules } from './layers.mjs';
import { features, missingTests } from './features.mjs';

test('production dependencies respect layers on all targets, including aliases and build scripts', () => {
  const check = (name, ...dependencies) => dependencyProblems({ name, dependencies });
  const engine = { name: 'bododownload-engine', path: '/engine' };
  assert.deepEqual(check('bododownload-lan', engine, { name: 'serde' }), []);
  assert.deepEqual(check('bododownload-cli', engine), []);
  assert.equal(check('bododownload-cli', { name: 'bododownload-slint', path: '/ui' }).length, 1);
  assert.deepEqual(check('bododownload', { ...engine, kind: 'dev' }), []);
  assert.equal(check('bododownload', engine).length, 1);
  assert.equal(check('bododownload-engine', { name: 'slint', rename: 'ui', target: 'cfg(windows)' }).length, 1);
  assert.equal(check('bododownload-slint', { name: 'tauri-build', kind: 'build' }).length, 1);
  assert.equal(check('bododownload-update-policy', { name: 'new-ui', path: '/ui' }).length, 1);
  assert.equal(check('unknown-package').length, 1);
});

test('source imports cannot bypass Cargo by reaching into another package', () => {
  const check = s => escapedModules(s, resolve('crate/src/lib.rs'), resolve('crate'));
  assert.deepEqual(check('#[path = "browser_host/protocol.rs"] mod protocol;'), []);
  assert.deepEqual(check('include!(concat!(env!("OUT_DIR"), "/generated.rs"));'), []);
  assert.equal(check('include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../shell/src/lib.rs"));').length, 1);
  assert.deepEqual(check('include_str!("../../data.json");'), []);
  assert.equal(check('#[path = "../../shell/app.rs"] mod app;').length, 1);
  assert.equal(check('include!(r#"../../shell/view.rs"#);').length, 1);
});

test('native test groups include every integration target and reject stale references', () => {
  const targets = [...new Set([...features.values()].flat())].map(name => ({ name, kind: ['test'] }));
  assert.deepEqual(missingTests(targets), []);
  assert.equal(missingTests(targets.slice(1)).length, 1);
  assert.equal(missingTests([...targets, { name: 'new', kind: ['test'] }]).length, 1);
  const cli = new Map([['cli', ['cli']]]);
  assert.deepEqual(missingTests([{ name: 'cli', kind: ['test'] }], cli), []);
  assert.equal(missingTests([{ name: 'cli', kind: ['bin'] }], cli).length, 1);
});

test('web components reject upward imports, including relative paths, exports and lazy imports', async () => {
  const eslint = new ESLint();
  async function findings(source, filePath = 'src/lib/ui/motion.ts') {
    const [result] = await eslint.lintText(source, { filePath });
    assert.equal(result.fatalErrorCount, 0);
    return result.messages.filter(m => m.ruleId === 'bodo/layers').length;
  }
  assert.equal(await findings("import '$lib/design/tokens';"), 0);
  assert.equal(await findings("export * from '../../features/downloads/actions';"), 1);
  assert.equal(await findings("import '$lib/api/downloads';"), 1);
  assert.equal(await findings("void import('@tauri-apps/api/core');"), 1);
  // A layer's index has no trailing slash.
  const api = 'src/lib/api/downloads.ts';
  for (const index of ['$lib/ui', '../ui', '$lib/ui/index', '$features', '../../app']) {
    assert.equal(await findings(`import '${index}';`, api), 1, index);
  }
  for (const allowed of ['$lib/uikit', '../format/transfer', './lan']) {
    assert.equal(await findings(`import '${allowed}';`, api), 0, allowed);
  }
  assert.equal(await findings("import '$lib/api';"), 1);
  assert.equal(await findings("import '../../gallery';", 'src/features/downloads/actions.ts'), 1);
});
