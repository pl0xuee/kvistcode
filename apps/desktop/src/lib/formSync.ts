/**
 * Whether a settings form should show the newly saved value. Every settings change, anywhere, hands
 * the form a new copy of what is saved: one with the same content, or one that arrives while the
 * form has unsaved edits, must not replace what was typed. `before` is the copy the form last saw
 * (null: none for this project yet).
 */
export function takesSaved<T>(draft: T, before: T | null, now: T, same: (a: T, b: T) => boolean): boolean {
  if (!before) return true;
  if (same(before, now)) return false;
  return same(draft, before) || same(draft, now);
}
