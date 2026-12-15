import { afterAll, beforeEach, describe, expect, it, vi } from "vitest";
import { draftGeneration, draftKey, onDraftsPurged, purgeAllDrafts, purgeDraft, saveDraft } from "./drafts";

const fakeDocument = { addEventListener: () => {}, removeEventListener: () => {}, visibilityState: "visible" };
vi.stubGlobal("document", fakeDocument);
vi.stubGlobal("window", { addEventListener: () => {}, removeEventListener: () => {} });
vi.stubGlobal("location", { hash: "", href: "http://phone.test/", search: "" });
vi.stubGlobal("history", { state: null, pushState: () => {}, replaceState: () => {}, back: () => {} });
afterAll(() => {
  vi.unstubAllGlobals();
});

beforeEach(() => {
  localStorage.clear();
});

describe("drafts after a purge", () => {
  it("ignores a late save from a composer that was open when the agent was deleted", () => {
    const genA = draftGeneration("a1");
    const genB = draftGeneration("a2");
    saveDraft("a1", "secret for a1", genA);
    saveDraft("a2", "keep for a2", genB);

    const forgotten: Array<string | null> = [];
    onDraftsPurged((id) => forgotten.push(id));
    purgeDraft("a1");

    // Unmounting composer flushes the text it held before the delete.
    saveDraft("a1", "secret for a1", genA);
    expect(localStorage.getItem(draftKey("a1"))).toBeNull();
    // Another agent's draft is untouched and still saves.
    saveDraft("a2", "updated for a2", genB);
    expect(localStorage.getItem(draftKey("a2"))).toBe("updated for a2");
    expect(forgotten).toContain("a1");
  });

  it("ignores a late save after unpair or token revocation", () => {
    const gen = draftGeneration("a5");
    saveDraft("a5", "private note", gen);

    const forgotten: Array<string | null> = [];
    onDraftsPurged((id) => forgotten.push(id));
    purgeAllDrafts();

    // Unmounting composer flushes after purgeAllDrafts().
    saveDraft("a5", "private note", gen);
    expect(localStorage.getItem(draftKey("a5"))).toBeNull();
    expect(forgotten).toContain(null);
  });
});

describe("Undo toast survival", () => {
  it("keeps an Undo toast when three other toasts arrive while it is open", async () => {
    const { pushToast, respondWithUndo, unpair } = await import("./controller");
    const { getState, setState } = await import("./store");
    setState({ toasts: [] });

    respondWithUndo("a1", "req-undo-1", "allow", "Approved", null);
    pushToast({ tone: "ok", title: "Done a2", body: null, agentId: "a2", reason: "done", duration: 5000 });
    pushToast({ tone: "ok", title: "Done a3", body: null, agentId: "a3", reason: "done", duration: 5000 });
    pushToast({ tone: "ok", title: "Done a4", body: null, agentId: "a4", reason: "done", duration: 5000 });

    const toasts = getState().toasts;
    expect(toasts.some((t) => t.action?.label === "Undo")).toBe(true);
    // Non-action toasts are still bounded.
    expect(toasts.filter((t) => !t.action).length).toBeLessThanOrEqual(2);

    // Unpairing resolves a pending confirm dialog and clears the Undo toast.
    const confirmed = new Promise<boolean>((resolve) => {
      setState({
        confirm: { title: "Delete?", body: "", confirmLabel: "Delete", destructive: true, resolve },
      });
    });
    unpair();
    expect(await confirmed).toBe(false);
    expect(getState().toasts.some((t) => t.action?.label === "Undo")).toBe(false);
  });
});
