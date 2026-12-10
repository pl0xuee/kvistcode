import { afterEach, describe, expect, it, vi } from "vitest";

const hostRef = vi.hoisted(() => ({ host: "server" as "server" | "tauri" | "mock" }));
const serverInvoke = vi.hoisted(() => vi.fn(async (..._args: unknown[]) => null));
const api = vi.hoisted(() => ({
  terminalWrite: vi.fn(async () => {}),
  terminalResize: vi.fn(async () => {}),
  terminalKill: vi.fn(async () => {}),
}));

vi.mock("@/lib/host", () => ({
  get host() {
    return hostRef.host;
  },
}));
vi.mock("./transport", () => ({ serverInvoke }));
vi.mock("@/lib/api", () => ({ api }));

import {
  isServerTask,
  isSigninId,
  safeLink,
  signinCode,
  signinFinished,
  signinStatus,
  signinStep,
  terminalControls,
  type SigninView,
} from "./signin";

function view(over: Partial<SigninView> = {}): SigninView {
  return {
    id: "signin-1",
    accountId: "acc",
    tool: "Claude Code",
    flow: "paste_code",
    phase: "starting",
    url: null,
    deviceCode: null,
    asksForCode: true,
    codeSent: false,
    log: "",
    message: null,
    signedIn: null,
    command: "claude auth login",
    version: 1,
    ...over,
  };
}

afterEach(() => {
  hostRef.host = "server";
  serverInvoke.mockClear();
  Object.values(api).forEach((f) => f.mockClear());
});

describe("signinStep", () => {
  it("waits until the tool prints a link", () => {
    expect(signinStep(view()).kind).toBe("busy");
    expect(signinStep(view({ phase: "installing" }))).toEqual({
      kind: "busy",
      text: "Installing Claude Code on the server…",
    });
    expect(signinStep(view({ phase: "waiting" })).kind).toBe("busy");
  });

  it("asks for a pasted code until one is sent", () => {
    const url = "https://claude.ai/oauth/authorize?x=1";
    expect(signinStep(view({ phase: "waiting", url }))).toEqual({
      kind: "open",
      url,
      deviceCode: null,
      pasteCode: true,
    });
    expect(signinStep(view({ phase: "waiting", url, codeSent: true }))).toMatchObject({ pasteCode: false });
  });

  it("shows a device code and asks for nothing", () => {
    const step = signinStep(
      view({ flow: "device_code", phase: "waiting", url: "https://auth.openai.com/codex/device", deviceCode: "AB12-CD34" }),
    );
    expect(step).toEqual({
      kind: "open",
      url: "https://auth.openai.com/codex/device",
      deviceCode: "AB12-CD34",
      pasteCode: false,
    });
  });

  it("reports how it ended", () => {
    expect(signinStep(view({ phase: "done", signedIn: true, message: "Signed in." }))).toEqual({
      kind: "finished",
      ok: true,
      text: "Signed in.",
    });
    expect(signinStep(view({ phase: "done", signedIn: false }))).toMatchObject({ ok: false });
    expect(signinStep(view({ phase: "failed" }))).toMatchObject({ kind: "finished", ok: false });
    expect(signinFinished("cancelled")).toBe(true);
    expect(signinFinished("verifying")).toBe(false);
  });
});

describe("links and ids", () => {
  it("opens only web links", () => {
    expect(safeLink("https://claude.ai/oauth?x=1")).toBe("https://claude.ai/oauth?x=1");
    expect(safeLink("javascript:alert(1)")).toBeNull();
    expect(safeLink("file:///etc/passwd")).toBeNull();
    expect(safeLink("not a link")).toBeNull();
  });

  it("tells the server's sign-ins and installs apart", () => {
    expect(isSigninId("signin-abc")).toBe(true);
    expect(isServerTask("task-abc")).toBe(true);
    expect(isServerTask("signin-abc")).toBe(false);
  });
});

describe("server calls", () => {
  it("passes the version to wait past and the code", async () => {
    await signinStatus("signin-1", 4);
    expect(serverInvoke).toHaveBeenLastCalledWith("signin_status", { signinId: "signin-1", after: 4 });
    await signinStatus("signin-1");
    expect(serverInvoke).toHaveBeenLastCalledWith("signin_status", { signinId: "signin-1", after: null });
    await signinCode("signin-1", "abc#def");
    expect(serverInvoke).toHaveBeenLastCalledWith("signin_code", { signinId: "signin-1", code: "abc#def" });
  });

  it("routes a server install's input and Stop to its own commands", async () => {
    const io = terminalControls("task-1");
    await io.write("y\r");
    await io.resize(80, 24);
    await io.kill();
    expect(serverInvoke.mock.calls).toEqual([
      ["task_input", { terminalId: "task-1", data: "y\r" }],
      ["task_stop", { terminalId: "task-1" }],
    ]);
    await terminalControls("signin-1").kill();
    expect(serverInvoke).toHaveBeenLastCalledWith("signin_cancel", { signinId: "signin-1" });
    expect(api.terminalKill).not.toHaveBeenCalled();
  });

  it("leaves every other terminal to the terminal commands", async () => {
    await terminalControls("t-7").write("x");
    expect(api.terminalWrite).toHaveBeenCalledWith("t-7", "x");
    hostRef.host = "tauri";
    await terminalControls("task-1").kill();
    expect(api.terminalKill).toHaveBeenCalledWith("task-1");
    expect(serverInvoke).not.toHaveBeenCalled();
  });
});
