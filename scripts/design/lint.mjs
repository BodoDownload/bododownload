#!/usr/bin/env node
// Fails when a component or stylesheet uses a raw colour or easing curve instead of a design token.
// Values belong in design/tokens.json (or as a role in src/lib/design/base.css). A line that really
// needs a literal (artwork, a QR code) ends with the comment `design-lint: allow <reason>`.
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { slintProblems } from './slint.mjs';

const ROOT = fileURLToPath(new URL('../..', import.meta.url));
const SKIP = new Set(['src/lib/design/tokens.css', 'src/lib/design/tokens.ts', 'src/lib/design/base.css', 'browser/chrome/tokens.css']);
const RULES = [
  [/#[0-9a-fA-F]{3,8}\b(?![\w-])/, 'raw colour: use a colour role (var(--ink), var(--on-veil)…)'],
  [/\brgba?\(/, 'raw colour: use a colour role'],
  [/cubic-bezier\(/, 'raw curve: use var(--ease-out), var(--ease-drawer)…'],
  [/<[a-z][\w-]*\b(?:[^<>]|=>)*\stitle=/, 'native title tooltip: the OS draws it in its own style; use data-tip, which src/lib/ui/tooltip.ts draws like every other tip'],
  [/content:\s*attr\(|\[data-tip\][^{]*::(after|before)/, 'pseudo-element tooltip: any parent that clips would cut it off; use data-tip, which src/lib/ui/tooltip.ts draws above everything'],
];

function* files(dir) {
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) { if (name !== 'node_modules') yield* files(path); }
    else if (/\.(svelte|css|slint)$/.test(name)) yield path;
  }
}

const problems = [];
for (const path of files(join(ROOT, 'crates/slint-app/ui'))) {
  if (!path.endsWith('.slint')) continue;
  for (const { line, message } of slintProblems(readFileSync(path, 'utf8'))) {
    problems.push(`${relative(ROOT, path)}:${line}  ${message}`);
  }
}
for (const path of [...files(join(ROOT, 'src')), ...files(join(ROOT, 'browser/chrome'))]) {
  const rel = relative(ROOT, path).split(sep).join('/');
  if (SKIP.has(rel)) continue;
  let text = readFileSync(path, 'utf8');
  // In Svelte files only the <style> block and style attributes are design; script logic is not.
  const lines = text.split('\n');
  let inScript = false;
  lines.forEach((line, index) => {
    if (/<script\b/.test(line)) inScript = true;
    if (inScript) { if (/<\/script>/.test(line)) inScript = false; if (!/cubic-bezier\(/.test(line)) return; }
    if (/design-lint: allow/.test(line)) return;
    for (const [pattern, message] of RULES) {
      if (pattern.test(line)) problems.push(`${rel}:${index + 1}  ${message}\n    ${line.trim().slice(0, 140)}`);
    }
  });
}

if (problems.length) {
  console.error(`design lint: ${problems.length} problem(s)\n\n${problems.join('\n')}`);
  process.exit(1);
}
