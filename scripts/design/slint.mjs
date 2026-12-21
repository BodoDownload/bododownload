// Check bindings across line breaks. Ignore comments and strings so URLs,
// literal copy and path data can never look like design declarations.
const token = /"(?:\\.|[^"\\])*"|\/\/[^\n]*|\/\*[\s\S]*?\*\//g;
const binding = /(?:\b([\w-]+)\s*)?\{|\}|\b([\w-]+)\s*:\s*([^;{}]+);/g;
const lengths = /^(?:spacing|(?:[\w-]+-)?gap|padding(?:-[\w-]+)?|inset|pad|trailing|(?:default-)?font-size|caption-size|letter-spacing|tracking|size|(?:icon|arrow)-size|border(?:-[\w-]+)?-radius|border-width)$/;
const control = /^(?:Action|Pill|BulkAction|Glyph|Field|InputText|SettingsInput|DestinationField|TimeInput|FormRow|FormCheckbox|Checkable|Choice|ChoiceRow|InlineRow|ListRow|SettingRow|PickerRow|Tile|TransferTile|TransferActions|OptionsToggle|InputRow|Toggle|Confirm)$/;
const hasLength = value => [...value.matchAll(/(?:\d*\.)?\d+(?:px|phx|rem|pt)\b/g)].some(m => parseFloat(m[0]) !== 0);

export function slintProblems(source) {
  const code = source.replace(token, text => {
    const blank = text.replace(/[^\n]/g, ' ');
    return text.startsWith('"') ? '"' + blank.slice(2) + '"' : blank;
  });
  const problems = [];
  const report = (index, message) => {
    const line = code.slice(0, index).split('\n').length;
    problems.push({ line, message });
  };
  for (const m of code.matchAll(/#[\da-f]{3,8}\b|\b(?:rgba?|hsla?|cubic-bezier)\s*\(/gi)) {
    report(m.index, 'Use Flow colour roles or Curves');
  }
  // Track nesting so an inner drawing can size itself independently from
  // its containing control. Check bindings both before and after children.
  const stack = [];
  for (const match of code.matchAll(binding)) {
    const [, element, name, value] = match;
    if (match[0] === '}') { stack.pop(); continue; }
    if (!name) { stack.push(element); continue; }
    if (control.test(stack.at(-1)) && /^(?:min-|max-)?height$/.test(name) && hasLength(value)) {
      report(match.index, 'Use Size for control height');
    }
    if ((lengths.test(name) && hasLength(value)) ||
        (name === 'font-weight' && /\b\d+\b/.test(value)) ||
        (name.endsWith('font-family') && value.includes('"')) ||
        (name === 'duration' && /\b[1-9]\d*(?:ms|s)\b/.test(value)) ||
        (/^(?:background|color|colorize|border-color|stroke|fill)$/.test(name) && /^(?:[a-z]+\.)?(?:white|black|red|green|blue)$/.test(value.trim()))) {
      report(match.index, `Use a Flow token for ${name}`);
    }
  }
  // Read-only paths and the invisible system clipboard have no editable UI.
  for (const m of code.matchAll(/\bTextInput\s*\{([^{}]*)/g)) {
    const base = /\bcomponent\s+InputText\s+inherits\s*$/.test(code.slice(0, m.index));
    if (!base && !/\bread-only\s*:\s*true\b/.test(m[1]) &&
        !(/\bwidth\s*:\s*0\b/.test(m[1]) && /\bheight\s*:\s*0\b/.test(m[1]))) {
      report(m.index, 'Use Field or SettingsInput for single-line editors');
    }
  }
  return problems;
}
