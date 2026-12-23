// The assistant's microphone in the browser: a refusal is said in a toast (the panel closes with the
// session), an unplugged one is replaced, and the window counts as the session's until it ends.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { toast } from "sonner";
import { onVoiceBus, vaSessionHere } from "@/lib/voiceBus";
import { configureServer, serverInvoke } from "../transport";
import { setMicFactory, type MicOptions } from "./voice";

vi.mock("@/lib/host", async (original) => ({
  ...(await original<typeof import("@/lib/host")>()),
  isServerHost: () => true,
}));

let sent: string[] = [];
let answer: Record<string, unknown> = {};
let online = true;
const errors = vi.spyOn(toast, "error").mockReturnValue(0);

beforeEach(() => {
  vi.useFakeTimers();
  sent = [];
  answer = { active: true, mic: true };
  online = true;
  errors.mockClear();
  configureServer({ token: "tok", level: "phone", commands: { va_audio: "phone", va_stop: "phone" } } as never);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      const command = decodeURIComponent(url.split("/").pop()!);
      sent.push(command);
      if (!online) throw new TypeError("offline");
      const reply = command === "va_start" ? { session: "s1" } : command === "va_audio" ? answer : null;
      return new Response(JSON.stringify(reply), { status: 200 });
    }),
  );
});

afterEach(async () => {
  // The session ends, and with it the relay.
  online = true;
  answer = { active: false };
  await vi.advanceTimersByTimeAsync(5000);
  expect(vaSessionHere()).toBe(false);
  setMicFactory(null);
  configureServer(null);
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const stops = () => sent.filter((c) => c === "va_stop").length;

describe("the assistant's microphone in the browser", () => {
  it("says once why it can't be used, and ends the session", async () => {
    setMicFactory(async () => {
      throw { name: "NotAllowedError" };
    });
    const events: unknown[] = [];
    const off = onVoiceBus("va-event", (e) => events.push(e));
    await serverInvoke("va_start");
    await vi.advanceTimersByTimeAsync(1000);
    off();
    expect(errors).toHaveBeenCalledTimes(1);
    expect(JSON.stringify(errors.mock.calls[0])).toContain("didn't allow the microphone");
    expect(stops()).toBe(1);
    expect(events).toEqual([]);
  });

  it("says nothing when the session was closed while the browser was asking", async () => {
    let refuse = (_: unknown) => {};
    setMicFactory(() => new Promise((_, reject) => (refuse = reject)));
    await serverInvoke("va_start");
    await vi.advanceTimersByTimeAsync(200);
    answer = { active: false };
    await vi.advanceTimersByTimeAsync(1000);
    refuse({ name: "NotAllowedError" });
    await vi.advanceTimersByTimeAsync(0);
    expect(errors).not.toHaveBeenCalled();
    expect(stops()).toBe(0);
  });

  it("opens another microphone when it is unplugged, or says there is none", async () => {
    const mics: MicOptions[] = [];
    let closed = 0;
    setMicFactory(async (opts) => {
      if (mics.length === 2) throw { name: "NotFoundError" };
      mics.push(opts);
      return { running: () => true, close: () => void closed++ };
    });
    await serverInvoke("va_start");
    await vi.advanceTimersByTimeAsync(200);
    expect(mics).toHaveLength(1);
    mics[0].onEnded!();
    await vi.advanceTimersByTimeAsync(200);
    expect(closed).toBe(1);
    expect(mics).toHaveLength(2);
    expect(errors).not.toHaveBeenCalled();
    mics[1].onEnded!();
    await vi.advanceTimersByTimeAsync(200);
    expect(JSON.stringify(errors.mock.calls)).toContain("No microphone found");
    expect(stops()).toBe(1);
  });

  it("stays this window's session while paused and while the connection drops", async () => {
    setMicFactory(async () => ({ running: () => true, close: () => {} }));
    expect(vaSessionHere()).toBe(false);
    await serverInvoke("va_start");
    expect(vaSessionHere()).toBe(true);
    answer = { active: true, mic: false };
    await vi.advanceTimersByTimeAsync(5000);
    expect(vaSessionHere()).toBe(true);
    online = false;
    await vi.advanceTimersByTimeAsync(5000);
    online = true;
    await vi.advanceTimersByTimeAsync(5000);
    expect(vaSessionHere()).toBe(true);
  });
});
