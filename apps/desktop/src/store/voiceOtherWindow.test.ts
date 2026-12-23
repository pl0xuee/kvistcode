import { beforeEach, describe, expect, it, vi } from "vitest";
import { emitVoiceBus, onVoiceBus, setVaRelaying } from "@/lib/voiceBus";
import type { VaEvent } from "@/lib/voiceAssistant";
import { useApp } from "./app";
import { useUi } from "./ui";
import { connectVoiceAssistant, resyncScreen, startVoiceAssistant, useVa } from "./voiceAssistant";

// On kvistcode-server every open window hears about the session: only the one it belongs to reports
// its screen ("this agent") and is moved by the assistant.
const h = vi.hoisted(() => ({ server: true, sent: [] as (string | null)[], start: () => {} }));
vi.mock("@/lib/host", async (original) => ({
  ...(await original<typeof import("@/lib/host")>()),
  isServerHost: () => h.server,
}));
vi.mock("@/lib/api", () => ({
  api: {
    vaActive: async () => false,
    vaStart: async () => h.start(),
    vaSetScreen: async (ctx: { agentId: string | null }) => void h.sent.push(ctx.agentId),
  },
  onVaEvent: async (cb: (e: VaEvent) => void) => onVoiceBus("va-event", cb),
}));

const listening = { type: "state", state: "listening", message: null };
const navigate = { type: "navigate", view: "usage", agentId: null };

async function connected(run: () => void | Promise<void>) {
  vi.stubGlobal("document", { addEventListener: () => {}, removeEventListener: () => {} });
  vi.stubGlobal("window", { getSelection: () => null });
  const off = connectVoiceAssistant();
  await Promise.resolve();
  try {
    await run();
  } finally {
    off();
    vi.unstubAllGlobals();
  }
}

beforeEach(() => {
  h.server = true;
  h.sent = [];
  h.start = () => {};
  setVaRelaying(false);
  useVa.getState().dismiss();
  const a1 = { id: "a1", archived: false, projectPath: "/p/one", status: "idle", lastActivityAt: 1 };
  useApp.setState({ settings: { voiceAssistant: { enabled: true } }, agents: { a1 } } as never);
  useUi.setState({ view: "agents", selectedAgentId: "a1" });
});

describe("a voice session with several windows open", () => {
  it("another window's session gets neither this screen nor moves it", () =>
    connected(() => {
      emitVoiceBus("va-event", listening);
      expect(useVa.getState().phase).toBe("listening");
      resyncScreen();
      emitVoiceBus("va-event", navigate);
      expect(h.sent).toEqual([]);
      expect(useUi.getState().view).toBe("agents");
    }));

  it("the window that starts it reports its screen once it has the session, and follows it", () =>
    connected(async () => {
      h.start = () => {
        expect(h.sent).toEqual([]);
        setVaRelaying(true);
      };
      await startVoiceAssistant();
      expect(h.sent).toEqual(["a1"]);
      emitVoiceBus("va-event", navigate);
      expect(useUi.getState().view).toBe("usage");
    }));

  it("the desktop app's window reports and follows as it is", () =>
    connected(() => {
      h.server = false;
      emitVoiceBus("va-event", listening);
      expect(h.sent).toEqual(["a1"]);
      emitVoiceBus("va-event", navigate);
      expect(useUi.getState().view).toBe("usage");
    }));
});
