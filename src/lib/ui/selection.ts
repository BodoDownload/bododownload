// Shared selection operations use visible display order for both pointer
// painting and Shift-click. None mutates the caller's set.
type Row = { id: string };

// Resolve once on pointer down. The name and tile are buttons inside a file,
// but the action buttons must never start a drag, even over a selected row.
export function dragOrigin(target: Element): 'file' | 'space' | 'control' {
  if (target.closest('.actions, :disabled')) return 'control';
  if (target.closest('[data-download-id]')) return 'file';
  if (target.closest('button, input, textarea, select, a[href], label, summary, [contenteditable], form, header, nav, dialog, [role="dialog"], .row, .thead, .section-head, .selection-bar, .tip')) return 'control';
  return 'space';
}

// Space belongs to a control someone tabbed to. Browsers also leave the focus on a clicked row or
// select box, where Space must still pause or resume the selection.
export function keepsSpace(target: Element, tabbed: boolean): boolean {
  return tabbed && target.closest('button, a[href], summary') !== null;
}

export function rangeOf(order: readonly string[], from: string, to: string): string[] {
  const a = order.indexOf(from), b = order.indexOf(to);
  if (a < 0 || b < 0) return [];
  return order.slice(Math.min(a, b), Math.max(a, b) + 1);
}

export function toggleRow(selected: ReadonlySet<string>, rows: readonly Row[], anchor: string, id: string, extend: boolean) {
  const ids = new Set(selected);
  if (extend && anchor) {
    const range = rangeOf(rows.map(row => row.id), anchor, id);
    if (range.length) {
      for (const entry of range) ids.add(entry);
      return { ids, anchor };
    }
  }
  if (ids.has(id)) ids.delete(id); else ids.add(id);
  return { ids, anchor: id };
}

export function groupState(rows: readonly Row[], selected: ReadonlySet<string>): boolean | 'mixed' {
  if (rows.length && rows.every(row => selected.has(row.id))) return true;
  return rows.some(row => selected.has(row.id)) ? 'mixed' : false;
}

export function toggleGroup(rows: readonly Row[], selected: ReadonlySet<string>) {
  const all = groupState(rows, selected) === true;
  const next = new Set(selected);
  for (const row of rows) {
    if (all) next.delete(row.id); else next.add(row.id);
  }
  return next;
}

export function selectAll(rows: readonly Row[], selected: ReadonlySet<string>) {
  return groupState(rows, selected) === true ? new Set<string>() : new Set(rows.map(row => row.id));
}
