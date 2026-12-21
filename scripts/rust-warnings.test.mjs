// Check Cargo's effective policy from both workspaces. A broken toolchain or
// an unrelated compilation failure must never pass for a rejected warning.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

for (const cwd of ['.', 'crates/slint-app']) {
  test(`Cargo rejects compiler and manifest warnings from ${cwd}`, t => {
    const dir = mkdtempSync(join(tmpdir(), 'bodo-warning-'));
    t.after(() => rmSync(dir, { recursive: true, force: true, maxRetries: 3 }));
    const manifest = join(dir, 'Cargo.toml');
    const source = join(dir, 'src/main.rs');
    const pkg = name => `[package]\nname = "${name}"\nversion = "0.1.0"\nedition = "2021"\n`;
    const root = pkg('probe') + '[workspace]\n';
    mkdirSync(join(dir, 'src'));
    mkdirSync(join(dir, 'dep/src'), { recursive: true });
    writeFileSync(join(dir, 'dep/Cargo.toml'), pkg('sample_dep'));
    writeFileSync(join(dir, 'dep/src/lib.rs'), 'pub fn used() {}');

    function check(expected) {
      const result = spawnSync('cargo', ['check', '--offline', '--color', 'never',
        '--manifest-path', manifest, '--target-dir', join(dir, 'target')], { cwd, encoding: 'utf8' });
      if (result.error) throw result.error;
      assert.equal(result.status, expected ? 101 : 0, result.stderr);
      if (expected) {
        assert.match(result.stderr, expected);
        assert.match(result.stderr, /warnings are denied by .build\.warnings./);
      }
    }

    writeFileSync(manifest, root);
    writeFileSync(source, 'fn main() { let unused = 1; }');
    check(/unused variable/);
    writeFileSync(source, 'fn main() {}');
    writeFileSync(manifest, root + '[dependencies]\nsample_dep = { path = "dep" }\n');
    check(/unused dependency/);
    writeFileSync(source, 'fn main() { sample_dep::used(); }');
    check();
  });
}
