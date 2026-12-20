import { describe, expect, it } from "vitest";
import { agentStatusMeta } from "./meta";
import { continuesLabel, waitingOnLimit } from "./resumes";

const NOW = new Date(2026, 9, 14, 10, 0, 0).getTime();
const at = (d: number, h: number) => new Date(2026, 9, 14 + d, h, 0, 0).getTime();
const time = (ms: number) => new Date(ms).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
const day = (ms: number) => new Date(ms).toLocaleDateString([], { weekday: "short" });

describe("continuesLabel", () => {
  it("says when Kvistcode carries on: at a time today, a day and time later", () => {
    expect(continuesLabel({ rateLimited: true, limitResetsAt: at(0, 19) }, NOW)).toBe(`Kvistcode continues at ${time(at(0, 19))}`);
    expect(continuesLabel({ rateLimited: true, limitResetsAt: at(2, 9) }, NOW)).toBe(`Kvistcode continues ${day(at(2, 9))} ${time(at(2, 9))}`);
  });
  it("says it is happening once the time has passed", () => {
    expect(continuesLabel({ rateLimited: true, limitResetsAt: NOW - 1 }, NOW)).toBe("Kvistcode is continuing it now");
  });
  it("is null when Kvistcode won't continue it", () => {
    expect(continuesLabel({ rateLimited: true, limitResetsAt: null }, NOW)).toBeNull();
    expect(continuesLabel({ rateLimited: false, limitResetsAt: at(0, 19) }, NOW)).toBeNull();
    expect(waitingOnLimit({ rateLimited: true })).toBe(false);
  });
});

describe("agentStatusMeta", () => {
  it("reads Waiting (warn) for a limit Kvistcode will continue, Error otherwise", () => {
    expect(agentStatusMeta({ status: "error", rateLimited: true, limitResetsAt: at(0, 19) })).toMatchObject({ label: "Waiting", color: "var(--warn)" });
    expect(agentStatusMeta({ status: "error", rateLimited: true, limitResetsAt: null }).label).toBe("Error");
    expect(agentStatusMeta({ status: "idle", rateLimited: false }).label).toBe("Idle");
  });
});
