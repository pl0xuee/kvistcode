import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { KEEPALIVE_MS, keepAlive } from "./usePreviewPage";

function fakeDoc() {
  const t = new EventTarget();
  const d = {
    hidden: false,
    focused: true,
    hasFocus: () => d.focused,
    addEventListener: t.addEventListener.bind(t),
    removeEventListener: t.removeEventListener.bind(t),
    dispatchEvent: t.dispatchEvent.bind(t),
  };
  return d;
}

describe("keepAlive", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("asks again every KEEPALIVE_MS while the window is in view", () => {
    const doc = fakeDoc();
    const win = new EventTarget();
    const refresh = vi.fn();
    const stop = keepAlive(refresh, doc as unknown as Document, win as unknown as Window);
    vi.advanceTimersByTime(KEEPALIVE_MS - 1000);
    expect(refresh).not.toHaveBeenCalled();
    vi.advanceTimersByTime(KEEPALIVE_MS);
    expect(refresh).toHaveBeenCalledTimes(1);
    stop();
    vi.advanceTimersByTime(KEEPALIVE_MS * 5);
    expect(refresh).toHaveBeenCalledTimes(1);
  });

  it("waits while hidden or blurred, then catches up on return", () => {
    const doc = fakeDoc();
    const win = new EventTarget();
    const refresh = vi.fn();
    const stop = keepAlive(refresh, doc as unknown as Document, win as unknown as Window);
    doc.focused = false;
    vi.advanceTimersByTime(KEEPALIVE_MS * 4);
    expect(refresh).not.toHaveBeenCalled();
    doc.focused = true;
    win.dispatchEvent(new Event("focus"));
    expect(refresh).toHaveBeenCalledTimes(1);
    // Not again on the next focus right after.
    win.dispatchEvent(new Event("focus"));
    expect(refresh).toHaveBeenCalledTimes(1);

    doc.hidden = true;
    vi.advanceTimersByTime(KEEPALIVE_MS * 4);
    expect(refresh).toHaveBeenCalledTimes(1);
    doc.hidden = false;
    doc.dispatchEvent(new Event("visibilitychange"));
    expect(refresh).toHaveBeenCalledTimes(2);
    stop();
  });
});
