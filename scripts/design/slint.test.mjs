import assert from 'node:assert/strict';
import test from 'node:test';
import { slintProblems } from './slint.mjs';

test('Flow rejects local styling, including multiline and conditional values', () => {
  for (const binding of [
    'spacing: 9px;', 'padding-left:\n 7px;', 'font-size: wide ? 15px : TypeScale.body;',
    'font-weight: 500;', 'font-family: "Other";', 'border-bottom-left-radius: 9px;',
    'icon-size: 21px;', 'background: #fff;', 'color: rgb(1,2,3);',
    'duration: 200ms;', 'easing: cubic-bezier(0,0,1,1);', 'Field { height: 60px; }',
    'TextInput { single-line: true; }', 'Action { Label { } height: 53px; }',
  ]) assert.ok(slintProblems(binding).length, binding);
});

test('Flow permits token bindings, geometry, copy, comments and zero', () => {
  assert.deepEqual(slintProblems(`
    // font-size: 14px;
    Action { caption: "Open"; icon-size: 0px; height: Flow.phone ? Size.touch : Size.action; }
    Label { text: "https://example.test/#fff"; font-size: TypeScale.label; }
    Rectangle { width: 128px; border-radius: self.height / 2; }
    /* spacing: 7px; */
    spacing: Space.md;
  `), []);
});

const app = { siblings: new Set(['state.slint', 'app.slint']) };
const flow = { library: true, siblings: new Set(['settings.slint', 'controls.slint']) };

test('app imports use the Flow entry point or local components', () => {
  assert.deepEqual(slintProblems(`
    import { Label, Space } from "@flow";
    import { Session } from "./state.slint";
    export * from "app.slint";
    import { ScrollView as View } from "std-widgets.slint";
  `, app), []);
  for (const source of [
    'import { Flow } from "flow.slint";',
    'import { Flow } from "./flow.slint";',
    'import { Field } from "controls.slint";',
    'export * from "@flow/settings.slint";',
    'import { Field } /* deep import */ from\n "../../design/flow/controls.slint";',
    'import { Field } from "@another-library";',
    'import { ScrollView, Button as Press } from "std-widgets.slint";',
    'export * from "std-widgets.slint";',
  ]) assert.match(slintProblems(source, app)[0].message, /@flow/, source);
});

test('Flow owns generated tokens and primitive wrappers and is independent of app state', () => {
  assert.deepEqual(slintProblems(`
    export * from "settings.slint";
    import { Space } from "flow.slint";
    export component Label inherits Text { font-size: TypeScale.body; }
    export component InputText inherits TextInput { single-line: true; }
    component Hint inherits Label { text: "Session.title"; }
    // Session.dismiss()
    Label { text: "A label"; }
    InputText { }
  `, flow), []);
  for (const source of [
    'import { Session } from "state.slint";',
    'export * from "../../crates/slint-app/ui/app.slint";',
    'import { Field } from "@flow";',
    'Label { text: Session.title; }',
    'TouchArea { clicked => { Session.dismiss(); } }',
    'component AnotherLabel inherits Text { }',
    'component AnotherEditor inherits TextInput { }',
    'ActionGroup { spacing: 7px; }',
  ]) assert.ok(slintProblems(source, flow).length, source);
});

test('primitive text and standard controls cannot bypass Flow', () => {
  for (const source of [
    'if root.failed: Text { }',
    'export component Label inherits Text { }',
    'export component InputText inherits TextInput { }',
    'export component App inherits Window { }',
    'component Input inherits\n /* renamed */ TextInput { }',
    'TextInput { read-only: true && root.disabled; }',
    'TextInput { width: 0px + Size.touch; height: 0; }',
    'TextInput { Rectangle { width: 0; height: 0; } }',
    'Button { }', 'component Editor inherits LineEdit { }', 'TextEdit { }',
  ]) assert.ok(slintProblems(source).length, source);
  assert.deepEqual(slintProblems(`
    clipboard := TextInput { width: 0; height: 0px; }
    if root.folder: TextInput { read-only: true; text: root.path; }
    Label { text: "Text { } Button { }"; }
  `), []);
});

test('row padding and gaps belong to Flow even when a screen uses a valid token', () => {
  for (const source of [
    'InputRow { spacing: Space.lg; }',
    'InlineRow { padding-left: SettingsStyle.inset; }',
    'FormRow { height: Size.action; }',
    'DestinationRow { min-height: Size.touch; }',
    'DialogActions { max-height: root.height; }',
    'import { DialogActions as Footer } from "@flow"; Footer { gap: Space.lg; }',
    'TransferActions { padding: 0; }',
    'component Menu inherits ActionGroup { padding_right: Space.md; }',
    'ActionGroup { Action { label: "Help"; } spacing <=> root.gap; }',
    'import { InputRow as Row } from "@flow"; component Form inherits Row {} Form { spacing: 0; }',
  ]) assert.match(slintProblems(source)[0].message, /shared Flow layout/, source);
  assert.deepEqual(slintProblems(`
    component InputRow inherits HorizontalLayout { spacing: Space.sm; @children }
    component ActionGroup inherits HorizontalLayout { padding-right: Space.field; @children }
  `, flow), []);
  assert.deepEqual(slintProblems(`
    ActionGroup { height: Size.action; Action { label: "Open"; height: root.height; } }
    DialogActions { width: parent.width; compact: true; }
    InputRow { HorizontalLayout { spacing: Space.md; Rectangle { height: 20px; } } }
  `), []);
});

test('field insets remain in Flow across renamed imports, subclasses and two-way bindings', () => {
  for (const source of [
    'Field { pad: Space.sm; }',
    'IconField { trailing: 0; }',
    'Paste { trailing <=> root.margin; }',
    'DestinationField { pad: parent.width / 2; }',
    'import { IconField as Search } from "@flow"; Search { pad: Size.search-lead; }',
    'component Link inherits Field { trailing: Size.touch; }',
    'component Link inherits Field {} Link { trailing: Size.touch; }',
  ]) assert.match(slintProblems(source)[0].message, /shared Flow layout/, source);
  assert.deepEqual(slintProblems('component IconField inherits Field { pad: Space.block; }', flow), []);
  assert.deepEqual(slintProblems(`
    component App inherits FlowWindow {
      private property <length> pad: Space.md;
      IconField { value <=> Session.query; height: Size.touch; }
    }
  `), []);
});

test('comments and literal strings cannot create imports, controls, or false line numbers', () => {
  const errors = slintProblems(`
    // import { Button } from "std-widgets.slint";
    Label { text: "https://example.test/#abc Text { }"; }
    /* TextInput { } Session.dismiss(); */
    Text { text: "real"; }
  `, flow);
  assert.equal(errors.length, 1);
  assert.equal(errors[0].line, 5);
  assert.match(errors[0].message, /Label/);
});

test('action labels belong to the button and fixed offsets cannot replace a measured group', () => {
  for (const source of [
    'Action { icon: Icons.open; tip: "Open"; }',
    'Pill { caption: ""; }',
    'FieldAction { Label { text: "Open"; } }',
    'import { Action as ButtonBase } from "@flow"; ButtonBase { icon: Icons.close; }',
  ]) assert.match(slintProblems(source)[0].message, /label or caption/, source);
  assert.match(slintProblems('Action { x: parent.width - 76px; label: "More"; }')[0].message, /ActionGroup/);
  assert.deepEqual(slintProblems('Action { x: parent.width - self.width - Space.sm; label: "Dismiss"; }'), []);
});
