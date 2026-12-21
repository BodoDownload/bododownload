// Slint owns syntax and type checking. Collect only the symbols, nested
// elements and direct property bindings needed by the Flow source rules.
const literals = /"(?:\\.|[^"\\])*"|\/\/[^\n]*|\/\*[\s\S]*?\*\//g;
const dependency = /\b(import|export)\s*(?:(\*|\{([^{}]*)\})\s*from\s*)?"([^"]*)"/dg;
const binding = /(?:(?:\bcomponent\s+([\w-]+)\s+inherits\s+)?\b([\w-]+)\s*)?\{|\}|\b([\w-]+)\s*(?::|<=>)\s*([^;{}]+);|\b((?:double[-_])?clicked)\s*(?:\(\s*\)\s*)?=>\s*\{/g;

function parse(source) {
  // Preserve offsets and empty strings. Read only import paths unmasked.
  const code = source.replace(literals, text => {
    const blank = text.replace(/[^\n]/g, ' ');
    return text.startsWith('"') ? '"' + blank.slice(1, -1) + '"' : blank;
  });
  const imports = [];
  const symbols = new Map();
  const stars = [];
  for (const m of code.matchAll(dependency)) {
    const path = source.slice(...m.indices[4]);
    const local = path.replace(/^\.\//, '');
    const names = (m[3] ?? '').split(',').map(s => s.trim()).filter(Boolean);
    imports.push({ index: m.index, kind: m[1], path, local, names });
    if (m[2] === '*') stars.push(local);
    for (const entry of names) {
      const [name, alias = name] = entry.split(/\s+as\s+/);
      symbols.set(alias, { local, type: name });
    }
  }
  for (const m of code.matchAll(/\bexport\s*\{([^{}]*)\}(?!\s*from\b)/g)) {
    for (const entry of m[1].split(',')) {
      const [name, alias] = entry.trim().split(/\s+as\s+/);
      if (alias) symbols.set(alias, { type: name });
    }
  }

  const elements = [{ properties: [] }];
  const stack = [...elements];
  for (const m of code.matchAll(binding)) {
    const [, component, type, property, value, click] = m;
    if (m[0] === '}') {
      stack.pop();
    } else if (property) {
      stack.at(-1)?.properties.push({ index: m.index, name: property.replaceAll('_', '-'), value: value.trim() });
    } else {
      if (click && stack.length) stack.at(-1).clickable = true;
      const item = { component, type, index: m.index, properties: [] };
      elements.push(item);
      stack.push(item);
      if (component) symbols.set(component, item);
    }
  }
  return { code, imports, symbols, stars, elements };
}

// Follow a wrapper to the library contract it inherits. Names live in
// individual modules, so two screens can define different local components
// called Confirm. Slint will diagnose cycles or missing exports separately.
export function slintModules(sources, library) {
  const modules = new Map(Array.from(sources, ([name, source]) => [name, parse(source)]));
  function resolve(file, name, seen = new Set()) {
    const symbol = file?.symbols.get(name);
    if (!file || !name) return;
    if (!symbol) {
      for (const path of file.stars) {
        const next = modules.get(path);
        if (!next || seen.has(next)) continue;
        seen.add(next);
        const found = resolve(next, name, seen);
        if (found) return found;
      }
      return;
    }
    if (seen.has(symbol)) return;
    seen.add(symbol);
    const scope = symbol.local ? modules.get(symbol.local) : file;
    // Inside Flow, stop at its own component definitions. The public
    // Label and InputText wrappers are the only primitive text owners.
    if (library && symbol.component) return { type: name };
    const base = resolve(scope, symbol.type, seen);
    const get = key => symbol.properties?.find(p => p.name === key)?.value;
    return {
      type: base?.type ?? symbol.type,
      label: get('label') ?? get('caption') ?? base?.label,
      role: get('accessible-role') ?? base?.role,
    };
  }
  for (const file of modules.values()) {
    file.resolve = name => resolve(file, name) ?? { type: name };
  }
  return modules;
}
