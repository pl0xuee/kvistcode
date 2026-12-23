import { describe, expect, it } from "vitest";
import { VA_MODEL_BEST, VA_MODEL_CHOICES, VA_MODEL_DEFAULT, VA_MODEL_LIVE } from "@/lib/voiceAssistant";
import { applyNavigation } from "./voiceAssistant";
import { useUi } from "./ui";

describe("assistant navigation and the diff review", () => {
  it("closes an open review when it goes somewhere else", () => {
    useUi.getState().setReviewAgent("a1");
    applyNavigation("mission_control", null, "board");
    expect(useUi.getState().reviewAgentId).toBeNull();
    expect(useUi.getState().missionTab).toBe("board");
    useUi.getState().setReviewAgent("a1");
    applyNavigation("settings", null, "assistant");
    expect(useUi.getState().reviewAgentId).toBeNull();
  });
  it("keeps the review when that is where it goes", () => {
    applyNavigation("review", "a2");
    expect(useUi.getState().reviewAgentId).toBe("a2");
  });
});

describe("voice assistant models", () => {
  it("offers the cheaper model first, as the default, the best one second, and GPT-Live", () => {
    expect(VA_MODEL_CHOICES.map((c) => c.value)).toEqual([VA_MODEL_DEFAULT, VA_MODEL_BEST, VA_MODEL_LIVE]);
    expect(VA_MODEL_DEFAULT).toBe("gpt-realtime-2.1-mini");
    expect(VA_MODEL_CHOICES[0].label).toBe("Cheaper (default)");
    expect(VA_MODEL_CHOICES[1].description).toContain("3× the cost");
  });
});
