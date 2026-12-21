// Mask comments and string contents without moving offsets. Only an import
// declaration reads its literal path back from the original source.
const token = /"(?:\\.|[^"\\])*"|\/\/[^\n]*|\/\*[\s\S]*?\*\//g;
const imports = /\b(?:import|export)\s*(?:(?:\*|\{([^{}]*)\})\s*from\s*)?"([^"]*)"/dg;
const binding = /(?:(?:\bcomponent\s+([\w-]+)\s+inherits\s+)?\b([\w-]+)\s*)?\{|\}|\b([\w-]+)\s*(?::|<=>)\s*([^;{}]+);/g;
const lengths = /^(?:spacing|(?:[\w-]+-)?gap|padding(?:-[\w-]+)?|inset|pad|trailing|(?:default-)?font-size|caption-size|letter-spacing|tracking|size|(?:icon|arrow)-size|border(?:-[\w-]+)?-radius|border-width)$/;
const field = /^(?:Field|IconField|Paste|DestinationField)$/;
const fixedRow = /^(?:InputRow|InlineRow|FormRow|DestinationRow|DialogActions|FieldAction)$/;
const actionGroup = /^(?:ActionGroup|TransferActions)$/;
const otherControl = /^(?:Action|Pill|BulkAction|Glyph|InputText|SettingsInput|TimeInput|FormCheckbox|Checkable|Choice|ChoiceRow|ListRow|SettingRow|NavigationRow|PickerRow|Tile|TransferTile|OptionsToggle|Toggle|Confirm)$/;
const isControl = type => field.test(type) || fixedRow.test(type) || actionGroup.test(type) || otherControl.test(type);
const height = /^(?:min-|max-|preferred-)?height$/;
const layoutGap = /^(?:spacing|padding(?:-[\w-]+)?|gap)$/;
const standardControl = /^(?:Button|StandardButton|LineEdit|TextEdit|CheckBox|ComboBox|SpinBox|RadioButton|Switch|Slider)$/;
const hasLength = value => [...value.matchAll(/(?:\d*\.)?\d+(?:px|phx|rem|pt)\b/g)].some(m => parseFloat(m[0]) !== 0);
const isZero = value => /^0(?:px|phx)?$/.test(value);

export function slintProblems(source, { library = false, siblings = new Set() } = {}) {
  const code = source.replace(token, text => {
    const blank = text.replace(/[^\n]/g, ' ');
    return text.startsWith('"') ? '"' + blank.slice(1, -1) + '"' : blank;
  });
  const problems = [];
  const report = (index, message) => {
    const line = code.slice(0, index).split('\n').length;
    problems.push({ line, message });
  };

  // Both layers may import siblings. Only Flow itself can reach generated
  // tokens. A re-export is a dependency just as much as a direct import.
  const aliases = new Map();
  const actions = new Set(['Action', 'Pill', 'FieldAction']);
  for (const m of code.matchAll(imports)) {
    const path = source.slice(...m.indices[2]);
    const local = path.replace(/^\.\//, '');
    const names = (m[1] ?? '').split(',').map(s => s.trim()).filter(Boolean);
    for (const entry of names) {
      const [name, alias] = entry.split(/\s+as\s+/);
      if (alias) {
        aliases.set(alias, name);
        if (actions.has(name)) actions.add(alias);
      }
    }
    if (!library && path === 'std-widgets.slint' && names.length && names.every(name => /^ScrollView(?:\s+as\s+\S+)?$/.test(name))) continue;
    if (library ? local === 'flow.slint' : path === '@flow') continue;
    if (local !== 'flow.slint' && /^[\w-]+\.slint$/.test(local) && siblings.has(local)) continue;
    report(m.index, library
      ? 'Flow may only import its own components or generated flow.slint'
      : 'Import shared controls and tokens from @flow, or use a local app file');
  }
  if (library) {
    for (const m of code.matchAll(/\bSession\b/g)) {
      report(m.index, 'Keep Session in the app. Pass data and callbacks to Flow');
    }
  }
  for (const m of code.matchAll(/#[\da-f]{3,8}\b|\b(?:rgba?|hsla?|cubic-bezier)\s*\(/gi)) {
    report(m.index, 'Use Flow colour roles or Curves');
  }
  // Follow local wrappers and renamed imports so moving an override into
  // a derived component cannot change the layout contract.
  for (const m of code.matchAll(/\bcomponent\s+([\w-]+)\s+inherits\s+([\w-]+)/g)) {
    // Diagnose forbidden primitive bases once at their definition. Label
    // and InputText are themselves the public wrappers around those bases.
    if (!isControl(m[1]) && !/^(?:Text|TextInput)$/.test(m[2])) aliases.set(m[1], m[2]);
  }
  function resolve(type) {
    const seen = new Set();
    while (aliases.has(type) && !seen.has(type)) {
      seen.add(type);
      type = aliases.get(type);
    }
    return type;
  }

  // Check only the element's own bindings. Nested drawings can use their
  // own geometry and can't make an editable input appear read-only.
  const stack = [];
  for (const match of code.matchAll(binding)) {
    const [, component, element, property, value] = match;
    if (match[0] === '}') {
      const item = stack.pop();
      if (item?.action && !item.named) {
        report(item.index, 'Give the action a label or caption for keyboard and screen reader users');
      }
      if (item?.input && !(item.readOnly || (item.zeroWidth && item.zeroHeight))) {
        report(item.index, 'Use Field or SettingsInput for single-line editors');
      }
      continue;
    }
    if (!property) {
      const type = resolve(element);
      const item = { type, index: match.index, action: !component && actions.has(element) };
      if (type === 'Window' && !library) {
        report(match.index, 'Use FlowWindow from @flow for app windows');
      } else if (type === 'Text' && !(library && component === 'Label')) {
        report(match.index, 'Use Label from @flow instead of Text');
      } else if (type === 'TextInput' && !(library && component === 'InputText')) {
        if (component) report(match.index, 'Use Field or SettingsInput instead of inheriting TextInput');
        else item.input = true;
      } else if (standardControl.test(type)) {
        report(match.index, 'Use a control from @flow instead of a standard widget');
      }
      stack.push(item);
      continue;
    }
    const name = property.replaceAll('_', '-');
    const item = stack.at(-1);
    const type = item?.type;
    if (item?.action && (name === 'label' || name === 'caption') && value.trim() !== '""') {
      item.named = true;
    }
    if (!library && item?.action && name === 'x' && /\b(?:parent|root)\.width\s*-/.test(value) && hasLength(value)) {
      report(match.index, 'Use ActionGroup or anchor the action by its measured width and a Space inset');
    }
    if (item?.input) {
      // The selectable folder path and the system clipboard have no editable UI.
      if (name === 'read-only') item.readOnly = value.trim() === 'true';
      if (name === 'width') item.zeroWidth = isZero(value.trim());
      if (name === 'height') item.zeroHeight = isZero(value.trim());
    }
    if (!library && (
      (field.test(type) && (name === 'pad' || name === 'trailing')) ||
      (fixedRow.test(type) && (height.test(name) || layoutGap.test(name))) ||
      (actionGroup.test(type) && layoutGap.test(name))
    )) {
      report(match.index, 'Keep ' + name + ' inside the shared Flow layout for ' + type);
      continue;
    }
    if (isControl(type) && height.test(name) && hasLength(value)) {
      report(match.index, 'Use Size for control height');
    }
    if ((lengths.test(name) && hasLength(value)) ||
        (name === 'font-weight' && /\b\d+\b/.test(value)) ||
        (name.endsWith('font-family') && value.includes('"')) ||
        (name === 'duration' && /\b[1-9]\d*(?:ms|s)\b/.test(value)) ||
        (/^(?:background|color|colorize|border-color|stroke|fill)$/.test(name) && /^(?:[a-z]+\.)?(?:white|black|red|green|blue)$/.test(value.trim()))) {
      report(match.index, 'Use a Flow token for ' + name);
    }
  }
  return problems;
}
