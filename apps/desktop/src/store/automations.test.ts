import { beforeEach, describe, expect, it } from "vitest";
import { useUi } from "./ui";

describe("Automations navigation", () => {
  beforeEach(() => {
    useUi.setState({ view: "agents", automationsTab: "schedules", triggerDraft: false, schedulePrefill: null });
  });

  it("opens the page on the tab asked for", () => {
    useUi.getState().openAutomations("triggers");
    expect(useUi.getState().view).toBe("schedules");
    expect(useUi.getState().automationsTab).toBe("triggers");
    expect(useUi.getState().triggerDraft).toBe(false);
  });

  it("asks the Triggers tab for a blank trigger until it has opened one", () => {
    useUi.getState().openNewTrigger();
    expect(useUi.getState()).toMatchObject({ view: "schedules", automationsTab: "triggers", triggerDraft: true });
    useUi.getState().clearTriggerDraft();
    expect(useUi.getState().triggerDraft).toBe(false);
  });

  it("brings a new schedule back to the Schedules tab", () => {
    useUi.getState().openAutomations("triggers");
    useUi.getState().openScheduleFor({});
    expect(useUi.getState()).toMatchObject({ view: "schedules", automationsTab: "schedules", schedulePrefill: {} });
  });
});
