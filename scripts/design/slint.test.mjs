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
    Action { icon-size: 0px; height: Flow.phone ? Size.touch : Size.action; }
    Label { text: "https://example.test/#fff"; font-size: TypeScale.label; }
    Rectangle { width: 128px; border-radius: self.height / 2; }
    /* spacing: 7px; */
    spacing: Space.md;
  `), []);
});
