import { describe, expect, it } from "vitest";
import { onTimelineGrew, timelineGrew } from "./scroll";

describe("timelineGrew", () => {
  it("reaches the screen's follow check while one is set, and nothing after", () => {
    let calls = 0;
    onTimelineGrew(() => calls++);
    timelineGrew();
    expect(calls).toBe(1);
    onTimelineGrew(null);
    timelineGrew();
    expect(calls).toBe(1);
  });
});
