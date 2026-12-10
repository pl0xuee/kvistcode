import { describe, expect, it } from "vitest";
import {
  badgeText,
  builtinSound,
  Escalations,
  finishedBody,
  isResumedBody,
  notifies,
  projectName,
  quietHoursActive,
  RepeatFilter,
  soundOn,
  stillWaitingBody,
  titleWithProject,
} from "./alerts";
import type { NotificationSettings, SoundSettings } from "@/lib/types";

const at = (hhmm: string) => {
  const [h, m] = hhmm.split(":").map(Number);
  return new Date(2026, 11, 9, h, m);
};

describe("quiet hours (as the desktop app keeps them)", () => {
  it("wraps midnight, and the same start and end means all day", () => {
    const night = { enabled: true, start: "22:00", end: "08:00" };
    expect(quietHoursActive(night, at("23:30"))).toBe(true);
    expect(quietHoursActive(night, at("07:59"))).toBe(true);
    expect(quietHoursActive(night, at("08:00"))).toBe(false);
    expect(quietHoursActive(night, at("12:00"))).toBe(false);
    const lunch = { enabled: true, start: "12:00", end: "13:00" };
    expect(quietHoursActive(lunch, at("12:30"))).toBe(true);
    expect(quietHoursActive(lunch, at("13:00"))).toBe(false);
    expect(quietHoursActive({ enabled: true, start: "09:00", end: "09:00" }, at("03:00"))).toBe(true);
  });

  it("is off when disabled or unreadable", () => {
    expect(quietHoursActive({ enabled: false, start: "00:00", end: "23:59" }, at("12:00"))).toBe(false);
    expect(quietHoursActive({ enabled: true, start: "9:00", end: "17:00" }, at("12:00"))).toBe(false);
    expect(quietHoursActive({ enabled: true, start: "25:00", end: "17:00" }, at("12:00"))).toBe(false);
  });
});

describe("alert text", () => {
  it("names the project once", () => {
    expect(projectName("/home/me/Projects/shop-app")).toBe("shop-app");
    expect(projectName("C:\\work\\shop-app\\")).toBe("shop-app");
    expect(projectName("")).toBe("");
    expect(titleWithProject("Fix tests", "shop-app")).toBe("Fix tests · shop-app");
    expect(titleWithProject("Review shop-app login", "Shop-App")).toBe("Review shop-app login");
    expect(titleWithProject("Fix tests", "  ")).toBe("Fix tests");
  });

  it("says what finished, shortened, else what the agent last said", () => {
    expect(finishedBody(3, null, null)).toBe("Everything finished. Its workflow (3 agents) is done.");
    expect(finishedBody(1, "  ", null)).toBe("Everything finished. Its workflow (1 agent) is done.");
    expect(finishedBody(null, null, "All\n tests pass.")).toBe(
      "Everything finished. Its workflow is done. Last message: “All tests pass.”",
    );
    expect(finishedBody(2, "Review\nfinished: 4 notes", "ignored")).toBe("Review finished: 4 notes");
    const long = finishedBody(null, "x".repeat(500), null);
    expect([...long]).toHaveLength(240);
    expect(long.endsWith("…")).toBe(true);
  });

  it("re-pings in minutes, and knows the soft resumed alert", () => {
    expect(stillWaitingBody(1)).toBe("Something has been waiting on you for over 1 minute.");
    expect(stillWaitingBody(5)).toBe("Something has been waiting on you for over 5 minutes.");
    expect(isResumedBody("Resumed 3 agents after your rate limit reset")).toBe(true);
    expect(isResumedBody("Finished.")).toBe(false);
  });
});

describe("switches", () => {
  const sounds: SoundSettings = {
    enabled: true,
    volume: 0.8,
    pack: "soft",
    onPermission: true,
    onDone: false,
    onError: true,
    customPermission: null,
    customDone: null,
    customError: null,
    chimeWhenWatching: true,
  };
  const notifications: NotificationSettings = {
    enabled: true,
    onPermission: false,
    onDone: true,
    onError: true,
    smartMute: true,
  };

  it("follow the master switch and the reason's own", () => {
    expect(soundOn(sounds, "permission")).toBe(true);
    expect(soundOn(sounds, "done")).toBe(false);
    expect(soundOn({ ...sounds, enabled: false }, "error")).toBe(false);
    expect(notifies(notifications, "permission")).toBe(false);
    expect(notifies(notifications, "done")).toBe(true);
    expect(notifies({ ...notifications, enabled: false }, "done")).toBe(false);
  });

  it("finds the pack's file, and drops a repeat within 400 ms", () => {
    expect(builtinSound("glass", "error")).toBe("sounds/glass/error.wav");
    const f = new RepeatFilter();
    expect(f.allow("done|soft|", 1000)).toBe(true);
    expect(f.allow("done|soft|", 1300)).toBe(false);
    expect(f.allow("error|soft|", 1300)).toBe(true);
    expect(f.allow("done|soft|", 1500)).toBe(true);
  });

  it("badges the tab's icon", () => {
    expect(badgeText(0)).toBe("");
    expect(badgeText(3)).toBe("3");
    expect(badgeText(12)).toBe("9+");
  });
});

describe("re-pinging a waiting approval", () => {
  const MIN = 60_000;

  it("goes out once, after the set minutes, and not during quiet hours", () => {
    const e = new Escalations();
    e.asked("a1", "r1", 0);
    const waiting = new Set(["a1"]);
    expect(e.due(waiting, 5, false, 4 * MIN)).toEqual([]);
    expect(e.due(waiting, 5, true, 6 * MIN)).toEqual([]);
    expect(e.due(waiting, 5, false, 6 * MIN)).toEqual([{ agentId: "a1", requestId: "r1" }]);
    e.escalated("a1", "r1");
    expect(e.due(waiting, 5, false, 20 * MIN)).toEqual([]);
    expect(e.due(waiting, 0, false, 20 * MIN)).toEqual([]);
  });

  it("restarts for a new request, and forgets answered ones", () => {
    const e = new Escalations();
    e.asked("a1", "r1", 0);
    e.asked("a1", "r1", 3 * MIN); // the same request again: the clock keeps running
    e.asked("a1", "r2", 4 * MIN);
    expect(e.due(new Set(["a1"]), 5, false, 6 * MIN)).toEqual([]);
    expect(e.due(new Set(["a1"]), 5, false, 9 * MIN)).toEqual([{ agentId: "a1", requestId: "r2" }]);
    e.answered("a1", "r1"); // an older one: still waiting on r2
    expect(e.size).toBe(1);
    e.answered("a1", "r2");
    expect(e.size).toBe(0);
  });

  it("tracks agents found waiting without an alert, and drops ones no longer waiting", () => {
    const e = new Escalations();
    expect(e.due(new Set(["a2"]), 1, false, 0)).toEqual([]);
    expect(e.due(new Set(["a2"]), 1, false, MIN)).toEqual([{ agentId: "a2", requestId: null }]);
    expect(e.due(new Set(), 1, false, 2 * MIN)).toEqual([]);
    expect(e.size).toBe(0);
  });
});
