# Using Flow

Import the [public controls](index.slint) from `@flow`. A screen supplies data and callbacks. Flow owns measurements, keyboard and pointer feedback, focus, and animation timing. Application state and file operations stay in the app.

## Compose the smallest complete control

| Layout | Example | What Flow measures |
| --- | --- | --- |
| A label, editor and button | `FormRow` containing a `Field` and `Action` | Row height, gap and editor insets |
| Actions inside a text field | `IconField` with `FieldAction` children | Leading and trailing space, per-button alignment |
| A short value in an options list | `ChoiceList` containing `InlineRow` and `TimeInput` | Width of the complete placeholder and clearance above and below focus |
| A group of file actions | `ActionGroup` with `placement: file` | Gap between visible buttons and space at the trailing edge |
| Confirmation buttons | `DialogActions` | Available width and minimum separation for normal, compact and destructive variants |

The following example gives the button a keyboard action, tooltip and accessible name through `Action`. The editor can shrink when the surrounding window gets narrower.

```slint
import { FormRow, Field, Action, Icons, Size } from "@flow";

export component EditableName inherits FormRow {
    in-out property <string> name <=> editor.value;
    title: "File name";
    editor := Field {
        hint: "Enter a file name";
        min-width: 0px; horizontal-stretch: 1;
    }
    Action {
        label: "Clear name"; icon: Icons.close; height: Size.touch;
        enabled: editor.has-text;
        clicked => { editor.value = ""; }
    }
}
```

Choose a token from [the shared scales](../tokens.json) for space around a group. To change space **inside** it, edit the owning Flow component and review every variant. The design checks follow wrappers across imports, so renaming a field or inheriting a row preserves those constraints.

## Exercise a variant

1. Add the smallest example that can demonstrate the behavior to the [component catalog](../catalog/catalog.slint). Use only the public `@flow` API. Run `pnpm gallery:flow`.
2. At 300px width, tab across the fields, try Enter in the first time field and edit the choice label. Compare compact, destructive and disabled buttons. Check both light and dark themes.
3. Add a focused test to [flow_catalog.rs](../../crates/slint-app/tests/flow_catalog.rs). Exercise the same change in context with `pnpm gallery:slint` and run [the complete checks](../README.md#reviewing-changes).

The [source rules](../../scripts/design/slint.mjs) catch forbidden bindings. The Slint compiler checks syntax and types. The software renderer and interaction tests verify the actual measurements and focus behavior.
