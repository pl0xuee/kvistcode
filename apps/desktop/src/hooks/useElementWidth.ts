import { useLayoutEffect, useRef, useState } from "react";

/**
 * Live content-box width of an element (for layouts whose menus live in portals). Pass "border" for the
 * border-box width when the element sets its own padding from the result: the content width would move
 * with that padding, and a width near a breakpoint would flip the padding back and forth every frame.
 */
export function useElementWidth<T extends HTMLElement>(
  box: "content" | "border" = "content",
): [React.RefObject<T | null>, number] {
  const ref = useRef<T | null>(null);
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const read = () => (box === "border" ? el.offsetWidth : el.clientWidth - padX(el));
    setWidth(read());
    const ro = new ResizeObserver(() => setWidth(read()));
    ro.observe(el);
    return () => ro.disconnect();
  }, [box]);
  return [ref, width];
}

function padX(el: HTMLElement): number {
  const s = getComputedStyle(el);
  return parseFloat(s.paddingLeft) + parseFloat(s.paddingRight);
}
