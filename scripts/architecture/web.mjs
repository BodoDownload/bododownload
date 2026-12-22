// Apply the same boundaries to static imports, re-exports and lazy imports.
// Resolve aliases and relative paths before comparing layers.
import { dirname, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const src = fileURLToPath(new URL('../../src', import.meta.url));
const local = path => relative(src, path).split(sep).join('/');

export function forbiddenImport(file, specifier) {
  const from = local(file);
  const target = specifier.replace(/^\$(lib|features)(?=\/|$)/, '$1');
  const to = target.startsWith('.') ? local(resolve(dirname(file), target)) : target;
  if (from.startsWith('lib/') && /^(?:features|app|gallery)(?:\/|$)/.test(to)) {
    return 'Shared modules cannot import a feature, shell or gallery. Pass values and callbacks in.';
  }
  if (from.startsWith('features/') && /^(?:app|gallery)(?:\/|$)/.test(to)) {
    return 'Features may not reach back into the app shell or gallery.';
  }
  if (/^lib\/(ui|design)\//.test(from) && /^(lib\/(api|format)(\/|$)|@tauri-apps\/)/.test(to)) {
    return 'Keep shared UI independent of download formatting and platform APIs.';
  }
  if (from.startsWith('lib/api/') && /^lib\/ui(\/|$)/.test(to)) {
    return 'API adapters must stay usable without the UI.';
  }
}

export const layers = {
  meta: { type: 'problem', schema: [] },
  create(context) {
    function inspect(node) {
      const specifier = node.source?.value;
      if (typeof specifier !== 'string') return;
      const message = forbiddenImport(context.filename, specifier);
      if (message) context.report({ node, message });
    }
    return { ImportDeclaration: inspect, ImportExpression: inspect, ExportNamedDeclaration: inspect, ExportAllDeclaration: inspect };
  },
};
