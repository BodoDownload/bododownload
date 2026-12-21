// Inspect Cargo's resolved package declarations, including optional features,
// renamed dependencies and targets that aren't installed on this machine.
import { execFileSync } from 'node:child_process';
import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../..', import.meta.url));
const layers = new Map([
  ['bododownload-engine', []],
  ['bododownload-cli', ['bododownload-engine']],
  ['bododownload-lan', ['bododownload-engine']],
  ['bododownload-update-policy', []],
  ['bododownload-native', ['bododownload-engine']],
  ['bododownload-slint', ['bododownload-engine', 'bododownload-lan', 'bododownload-update-policy']],
  ['bododownload', ['bododownload-slint', 'bododownload-update-policy']],
]);

export function dependencyProblems({ name, dependencies }) {
  const allowed = layers.get(name);
  if (!allowed) return [`Assign ${name} to a layer in scripts/architecture/layers.mjs`];
  const problems = [];
  for (const dep of dependencies) {
    if (dep.kind === 'dev') continue;
    const shell = /^tauri(?:-|$)/.test(dep.name);
    const renderer = /^(?:i-)?slint(?:-|$)/.test(dep.name);
    if (((dep.path || layers.has(dep.name)) && !allowed.includes(dep.name))
        || (shell && name !== 'bododownload') || (renderer && name !== 'bododownload-slint')) {
      problems.push(`${name} cannot depend on ${dep.name} (${dep.target ?? 'all targets'})`);
    }
  }
  return problems;
}

// An out-of-package #[path] or include! would bypass the manifest entirely.
// Data fixtures and resources are not Rust modules.
export function escapedModules(source, file, packageDir) {
  const imports = /(?:#\s*\[\s*path\s*=|\binclude\s*!\s*\()\s*(?:r?#*"([^"]+)"|(concat!\s*\(\s*env!\s*\(\s*"OUT_DIR"\s*\)\s*,\s*"\/[\w.-]+"\s*\)))?/g;
  const problems = [];
  for (const [, path, generated] of source.matchAll(imports)) {
    if (generated) continue;
    if (!path) {
      problems.push(relative(root, file) + ' must use a literal Rust module path or a generated file in OUT_DIR.');
      continue;
    }
    const destination = relative(packageDir, resolve(dirname(file), path));
    if (destination === '..' || destination.startsWith('..' + sep)) {
      problems.push(`${relative(root, file)} imports ${path} outside its package. Use a Cargo dependency.`);
    }
  }
  return problems;
}

export function metadata(manifest) {
  const args = ['metadata', '--format-version=1', '--no-deps', '--locked', '--manifest-path', manifest];
  return JSON.parse(execFileSync('cargo', args, { cwd: root, encoding: 'utf8' })).packages;
}

export function checkPackages(packages) {
  const problems = packages.flatMap(dependencyProblems);
  for (const pkg of packages) {
    const dir = dirname(pkg.manifest_path);
    const src = join(dir, 'src');
    for (const name of readdirSync(src, { recursive: true })) {
      if (!name.endsWith('.rs')) continue;
      const file = join(src, name);
      problems.push(...escapedModules(readFileSync(file, 'utf8'), file, dir));
    }
  }
  return problems;
}
