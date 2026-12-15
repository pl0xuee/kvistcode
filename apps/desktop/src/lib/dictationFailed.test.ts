import { beforeEach, describe, expect, it, vi } from "vitest";

const toastError = vi.fn();
const voiceCancel = vi.fn(() => Promise.resolve());
vi.mock("sonner", () => ({ toast: { error: (...a: unknown[]) => toastError(...a), info: vi.fn() } }));
vi.mock("./api", async (orig) => ({
  ...(await orig<typeof import("./api")>()),
  api: { voiceCancel: () => voiceCancel() },
}));

const { dictationFailed, useDictation } = await import("./dictation");

beforeEach(() => {
  toastError.mockReset();
  voiceCancel.mockClear();
});

describe("the microphone failing mid-dictation", () => {
  it("ends the recording and says why", () => {
    useDictation.setState({ phase: "recording", owner: "composer", level: 0.4 });
    dictationFailed("The microphone stopped working: device unplugged.");
    expect(useDictation.getState()).toMatchObject({ phase: "idle", owner: null, level: 0 });
    expect(toastError).toHaveBeenCalledWith("Dictation stopped", {
      description: "The microphone stopped working: device unplugged.",
    });
    expect(voiceCancel).toHaveBeenCalledOnce();
  });

  it("leaves a transcription in progress alone (it reports its own error)", () => {
    useDictation.setState({ phase: "transcribing", owner: "composer" });
    dictationFailed("gone");
    expect(useDictation.getState().phase).toBe("transcribing");
    expect(toastError).not.toHaveBeenCalled();
    expect(voiceCancel).not.toHaveBeenCalled();
  });
});
