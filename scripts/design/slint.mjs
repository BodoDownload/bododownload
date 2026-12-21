import { slintModules } from './slint-symbols.mjs';

const lengths = /^(?:spacing|(?:[\w-]+-)?gap|padding(?:-[\w-]+)?|inset|pad|trailing|(?:default-)?font-size|caption-size|letter-spacing|tracking|size|(?:icon|arrow)-size|border(?:-[\w-]+)?-radius|border-width)$/;
const field = /^(?:Field|IconField)$/;
const fixedRow = /^(?:InputRow|InlineRow|FormRow|DialogActions|FieldAction)$/;
const action = /^(?:Action|Pill|FieldAction)$/;
const otherControl = /^(?:Glyph|InputText|SettingsInput|TimeInput|FormCheckbox|Checkable|Choice|ChoiceRow|ListRow|NavigationRow)$/;
const isControl = type => field.test(type) || fixedRow.test(type) || type === 'ActionGroup' || action.test(type) || otherControl.test(type);
const height = /^(?:min-|max-|preferred-)?height$/;
const layoutGap = /^(?:spacing|padding(?:-[\w-]+)?|gap)$/;
const standardControl = /^(?:Button|StandardButton|LineEdit|TextEdit|CheckBox|ComboBox|SpinBox|RadioButton|Switch|Slider)$/;
const hasLength = value => [...value.matchAll(/(?:\d*\.)?\d+(?:px|phx|rem|pt)\b/g)].some(m => parseFloat(m[0]) !== 0);
const isZero = value => /^0(?:px|phx)?$/.test(value);

export function slintProblems(source, options = {}) {
  return slintGroupProblems(new Map([['snippet.slint', source]]), options).get('snippet.slint');
}

export function slintGroupProblems(sources, { library = false, catalog = false, siblings = new Set(sources.keys()) } = {}) {
  const issues = new Map();
  for (const [name, file] of slintModules(sources, library)) {
    issues.set(name, check(file, { library, catalog, siblings, gallery: name === 'gallery.slint' }));
  }
  return issues;
}

function check(file, { library, catalog, gallery, siblings }) {
  const problems = [];
  const report = (index, message) => {
    const line = file.code.slice(0, index).split('\n').length;
    problems.push({ line, message });
  };

  // The gallery is the only bridge between the app and the isolated
  // catalog. Neither the library nor its examples may depend on the app.
  for (const { index, kind, path, local, names } of file.imports) {
    if (catalog) {
      if (path !== '@flow') report(index, 'The component catalog may only import @flow');
      continue;
    }
    if (!library && gallery && kind === 'export' && path === '@catalog' && names.length === 1 && names[0] === 'FlowCatalog') continue;
    if (!library && path === 'std-widgets.slint' && names.length && names.every(name => /^ScrollView(?:\s+as\s+\S+)?$/.test(name))) continue;
    if (library ? local === 'flow.slint' : path === '@flow') continue;
    if (local !== 'flow.slint' && /^[\w-]+\.slint$/.test(local) && siblings.has(local)) continue;
    report(index, library
      ? 'Flow may only import its own components or generated flow.slint'
      : 'Import shared controls and tokens from @flow, or use a local app file');
  }
  if (library || catalog) {
    for (const m of file.code.matchAll(/\bSession\b/g)) {
      report(m.index, 'Keep Session in the app. Pass data and callbacks to Flow');
    }
  }
  // Nonempty string contents are masked with spaces. Empty checks still
  // express visibility, while a translated label must never select an action.
  const comparesCopy = /\.(?:label|caption|state|headline|panel|group)\s*[!=]=\s*" +"|" +"\s*[!=]=\s*[\w.-]+\.(?:label|caption|state|headline|panel|group)\b/g;
  for (const m of file.code.matchAll(comparesCopy)) {
    report(m.index, 'Use a typed action or state in place of displayed text');
  }
  for (const m of file.code.matchAll(/#[\da-f]{3,8}\b|\b(?:rgba?|hsla?|cubic-bezier)\s*\(/gi)) {
    report(m.index, 'Use Flow colour roles or Curves');
  }

  // Only inspect direct bindings. A nested label cannot name its button,
  // and geometry inside a drawing does not size the surrounding control.
  for (const item of file.elements) {
    const { type, label, role } = file.resolve(item.type);
    const { index, component, properties } = item;
    const get = key => properties.find(p => p.name === key)?.value;
    const button = action.test(type);
    if (type === 'TouchArea' && item.clickable && !/^(?:MouseCursor\.)?text$/.test(get('mouse-cursor'))) {
      report(index, 'Use ClickArea for clickable regions so the cursor follows the action');
    }
    if (library && component === 'ClickArea' && get('mouse-cursor') !== 'pointer') {
      report(index, 'ClickArea must use the pointer cursor');
    }
    if (type === 'Window' && !library) {
      report(index, 'Use FlowWindow from @flow for app windows');
    } else if (type === 'Text' && !(library && component === 'Label')) {
      report(index, 'Use Label from @flow instead of Text');
    } else if (type === 'TextInput' && !(library && component === 'InputText')) {
      if (component) report(index, 'Use Field or SettingsInput instead of inheriting TextInput');
      else if (get('read-only') !== 'true' && !(isZero(get('width')) && isZero(get('height')))) {
        report(index, 'Use Field or SettingsInput for single-line editors');
      }
    } else if (standardControl.test(type)) {
      report(index, 'Use a control from @flow instead of a standard widget');
    }
    const accessibleName = get('label') ?? get('caption') ?? label;
    const interactive = /^(button|checkbox|switch)$/.test(get('accessible-role') ?? role);
    if (button && !component && (!accessibleName || accessibleName === '""')) {
      report(index, 'Give the action a label or caption for keyboard and screen reader users');
    }
    for (const { name, value, index } of properties) {
      if (!library && button && name === 'x' && /\b(?:parent|root)\.width\s*-/.test(value) && hasLength(value)) {
        report(index, 'Use ActionGroup or anchor the action by its measured width and a Space inset');
      }
      if (!library && (
        (field.test(type) && (name === 'pad' || name === 'trailing')) ||
        (fixedRow.test(type) && (height.test(name) || layoutGap.test(name))) ||
        (type === 'ActionGroup' && layoutGap.test(name))
      )) {
        report(index, 'Keep ' + name + ' inside the shared Flow layout for ' + type);
        continue;
      }
      if ((isControl(type) || interactive) && height.test(name) && hasLength(value)) {
        report(index, 'Use Size for control height');
      }
      if ((lengths.test(name) && hasLength(value)) ||
          (name === 'font-weight' && /\b\d+\b/.test(value)) ||
          (name.endsWith('font-family') && value.includes('"')) ||
          (name === 'duration' && /\b[1-9]\d*(?:ms|s)\b/.test(value)) ||
          (/^(?:background|color|colorize|border-color|stroke|fill)$/.test(name) && /^(?:[a-z]+\.)?(?:white|black|red|green|blue)$/.test(value))) {
        report(index, 'Use a Flow token for ' + name);
      }
    }
  }
  return problems;
}
