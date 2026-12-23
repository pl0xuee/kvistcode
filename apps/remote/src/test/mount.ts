/**
 * Keeps one function component alive without a DOM, for tests of what it does over time (effects, taps,
 * leaving the screen). Children are not rendered: `find` looks them up in the returned tree by props, and
 * one that matters is mounted on its own. The test file needs
 * `vi.mock("react", async () => (await import("@/test/mount")).hooks)`.
 */
type Deps = readonly unknown[] | undefined;
interface Slot {
  value?: unknown;
  deps?: Deps;
  cleanup?: void | (() => void);
}
interface Instance {
  slots: Slot[];
  effects: (() => void)[];
  render: () => void;
}
export interface Element {
  type: unknown;
  props: Record<string, any>;
}

let current: Instance | null = null;
let at = 0;

function slot(): [Slot, Instance, boolean] {
  const inst = current!;
  const fresh = at === inst.slots.length;
  if (fresh) inst.slots.push({});
  return [inst.slots[at++], inst, fresh];
}
const changed = (a: Deps, b: Deps) => !a || !b || a.length !== b.length || a.some((x, i) => !Object.is(x, b[i]));

function useState(initial: unknown) {
  const [s, inst, fresh] = slot();
  if (fresh) s.value = typeof initial === "function" ? initial() : initial;
  const set = (next: unknown) => {
    const value = typeof next === "function" ? next(s.value) : next;
    if (Object.is(value, s.value)) return;
    s.value = value;
    inst.render();
  };
  return [s.value, set];
}
function useRef(initial: unknown) {
  const [s, , fresh] = slot();
  if (fresh) s.value = { current: initial };
  return s.value;
}
function useMemo(make: () => unknown, deps: Deps) {
  const [s, , fresh] = slot();
  if (fresh || changed(s.deps, deps)) Object.assign(s, { value: make(), deps });
  return s.value;
}
function useEffect(run: () => void | (() => void), deps?: Deps) {
  const [s, inst, fresh] = slot();
  if (!fresh && !changed(s.deps, deps)) return;
  s.deps = deps;
  inst.effects.push(() => {
    s.cleanup?.();
    s.cleanup = run();
  });
}
function useSyncExternalStore(subscribe: (cb: () => void) => () => void, get: () => unknown) {
  const inst = current!;
  useEffect(() => subscribe(() => inst.render()), []);
  return get();
}

export const hooks = {
  useState,
  useRef,
  useMemo,
  useEffect,
  useLayoutEffect: useEffect,
  useCallback: (fn: unknown, deps: Deps) => useMemo(() => fn, deps),
  useImperativeHandle: () => {},
  useId: () => "id",
  useSyncExternalStore,
  createContext: (value: unknown) => ({ value }),
  useContext: (c: { value: unknown }) => c.value,
  memo: (c: unknown) => c,
  forwardRef: (c: unknown) => c,
  Fragment: "fragment",
  Component: class {},
};

export function mount<P>(component: unknown, props: P) {
  let tree: unknown;
  let gone = false;
  let again = false;
  const inst: Instance = {
    slots: [],
    effects: [],
    render: () => {
      // Asked for while rendering or running effects: once more when that is done.
      if (gone) return;
      again = true;
      if (current === inst || running) return;
      running = true;
      while (again) {
        again = false;
        const outer: [Instance | null, number] = [current, at];
        [current, at] = [inst, 0];
        tree = (component as (p: P) => unknown)(props);
        [current, at] = outer;
        for (const effect of inst.effects.splice(0)) effect();
      }
      running = false;
    },
  };
  let running = false;
  inst.render();
  return {
    find: (match: (e: Element) => boolean) => find(tree, match),
    update: (next: P) => {
      props = next;
      inst.render();
    },
    unmount: () => {
      gone = true;
      for (const s of inst.slots) s.cleanup?.();
    },
  };
}

function find(node: unknown, match: (e: Element) => boolean): Element | undefined {
  if (Array.isArray(node)) {
    for (const n of node) {
      const hit = find(n, match);
      if (hit) return hit;
    }
    return undefined;
  }
  if (!node || typeof node !== "object" || !("props" in node)) return undefined;
  const e = node as Element;
  return match(e) ? e : find(e.props?.children, match);
}

/** The words directly inside an element. */
export const words = (e: Element) => [e.props.children].flat().filter((c) => typeof c === "string").join("");
