import { afterAll, beforeEach, describe, expect, it, vi } from "vitest";
import { mount, words, type Element } from "@/test/mount";

vi.mock("react", async () => (await import("@/test/mount")).hooks);
vi.stubGlobal("document", { addEventListener: () => {}, removeEventListener: () => {}, visibilityState: "visible" });
vi.stubGlobal("window", { addEventListener: () => {}, removeEventListener: () => {}, matchMedia: () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }) });
vi.stubGlobal("location", { hash: "", href: "http://phone.test/", search: "" });
vi.stubGlobal("history", { state: null, pushState: () => {}, replaceState: () => {}, back: () => {} });
afterAll(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const sendPrompt = vi.fn(async (..._args: unknown[]) => true);
const respondToPermission = vi.fn(async (..._args: unknown[]) => true);
const answerQuestion = vi.fn(async (..._args: unknown[]) => true);
const commitWork = vi.fn(async (..._args: unknown[]): Promise<unknown> => null);
const pushToast = vi.fn();
vi.mock("@/lib/controller", async (original) => ({
  ...(await original<typeof import("@/lib/controller")>()),
  sendPrompt: (...a: unknown[]) => sendPrompt(...a),
  respondToPermission: (...a: unknown[]) => respondToPermission(...a),
  answerQuestion: (...a: unknown[]) => answerQuestion(...a),
  commitWork: (...a: unknown[]) => commitWork(...a),
  secretFilesFor: async () => [],
  pushToast: (t: unknown) => pushToast(t),
}));

const { setState } = await import("@/lib/store");
const { settleConfirm } = await import("@/lib/confirm");
const { draftKey, purgeAllDrafts } = await import("@/lib/drafts");
const { Composer } = await import("./Composer");
const { CommitSheet } = await import("./CommitSheet");
const { Dock } = await import("./dock/Dock");
const { QuickAnswer } = await import("./QuickAnswer");
const { NewAgent } = await import("@/screens/NewAgent");
import type { Agent } from "@/lib/types";

const agent = (extra: object = {}) =>
  ({ id: "a1", title: "Fix it", status: "working", provider: "claude", accountId: "acc", projectPath: "/p", queue: [], pendingPermissions: 0, ...extra }) as unknown as Agent;
const labelled = (label: string) => (e: Element) => String(e.props["aria-label"] ?? "").startsWith(label);
const saying = (text: string) => (e: Element) => typeof e.props.onClick === "function" && words(e).includes(text);
const tick = () => new Promise((r) => setTimeout(r, 0));

beforeEach(() => {
  vi.useRealTimers();
  vi.clearAllMocks();
  localStorage.clear();
  setState({ agents: { a1: agent() }, permissions: {}, resolving: {}, timelines: {}, pendingPrompts: {}, confirm: null, stateStatus: "ready", busy: {} });
});

describe("Stop & send", () => {
  it("empties the box at once, so what is typed while it goes out stays", async () => {
    localStorage.setItem(draftKey("a1"), "do this instead");
    let sent!: (ok: boolean) => void;
    sendPrompt.mockReturnValueOnce(new Promise<boolean>((r) => (sent = r)));
    const composer = mount(Composer, { agent: agent() });
    const box = () => composer.find((e) => e.type === "textarea")!;
    expect(box().props.value).toBe("do this instead");
    composer.find(saying("Stop & send"))!.props.onClick();
    settleConfirm(true);
    await tick();
    expect(sendPrompt).toHaveBeenCalledWith("a1", "do this instead", [], undefined, "interrupt");
    expect(box().props.value).toBe("");
    const typed = { value: "and then that", style: {}, scrollHeight: 20 };
    (box().props.onInput ?? box().props.onChange)({ target: typed, currentTarget: typed });
    expect(box().props.value).toBe("and then that");
    sent(true);
    await tick();
    expect(box().props.value).toBe("and then that");
    composer.unmount();
    expect(localStorage.getItem(draftKey("a1"))).toBe("and then that");
  });

  it("keeps the text when the question is answered with no", async () => {
    localStorage.setItem(draftKey("a1"), "do this instead");
    const composer = mount(Composer, { agent: agent() });
    composer.find(saying("Stop & send"))!.props.onClick();
    settleConfirm(false);
    await tick();
    expect(sendPrompt).not.toHaveBeenCalled();
    expect(composer.find((e) => e.type === "textarea")!.props.value).toBe("do this instead");
    composer.unmount();
  });
});

describe("messages a reload cut off", () => {
  it("wait for the conversation before they come back into the box", () => {
    localStorage.setItem("kvistcode.unsent.a1", JSON.stringify([{ key: "k1", text: "got through", afterSeq: 4 }, { key: "k2", text: "did not", afterSeq: 4 }]));
    const composer = mount(Composer, { agent: agent() });
    const box = () => composer.find((e) => e.type === "textarea")!.props.value;
    expect(box()).toBe("");
    const items = [{ id: "u5", agentId: "a1", seq: 5, ts: 5, kind: "user_message", text: "got through" }];
    setState({ timelines: { a1: { status: "ready", items } } as never });
    expect(box()).toBe("did not");
    composer.unmount();
  });
});

describe("the dock, when the next request takes the answered one's place", () => {
  const options = [
    { id: "yes", name: "Allow", kind: "allow_once" },
    { id: "no", name: "Deny", kind: "reject_once" },
  ];
  const permission = (requestId: string, seq: number) => ({ id: requestId, requestId, agentId: "a1", seq, ts: seq, kind: "permission", title: `Run ${requestId}`, toolKind: "execute", options, resolution: null });
  const question = (requestId: string, seq: number) => ({
    id: requestId, requestId, agentId: "a1", seq, ts: seq, kind: "question", message: "Which?", resolution: null,
    fields: [{ id: "q", kind: "single", options: [{ value: "a", label: "A" }, { value: "b", label: "B" }] }],
  });
  /** The card's own component, two levels in, as it is on screen now. */
  const card = (dock: Pick<ReturnType<typeof mount>, "find">) => {
    const need = dock.find((e) => !!e.props.need)!;
    const shown = mount(need.type, need.props).find((e) => !!e.props.item)!;
    return mount(shown.type, shown.props);
  };

  const tapAllow = async (dock: Parameters<typeof card>[0]) => {
    card(dock).find(labelled("Allow"))!.props.onClick();
    await vi.advanceTimersByTimeAsync(0);
  };

  // The newest is shown first, so r1 goes before r2.
  it("lets a double tap answer only the first", async () => {
    vi.useFakeTimers({ now: 1_000_000 });
    setState({ permissions: { r1: permission("r1", 2), r2: permission("r2", 1) } as never });
    const dock = mount(Dock, { agent: agent(), onSwitchAccount: () => {} });
    await tapAllow(dock);
    expect(respondToPermission.mock.calls).toEqual([["a1", "r1", "yes"]]);
    setState({ resolving: { r1: true } as never });
    vi.advanceTimersByTime(200);
    await tapAllow(dock);
    expect(respondToPermission).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(400);
    await tapAllow(dock);
    expect(respondToPermission.mock.calls[1]).toEqual(["a1", "r2", "yes"]);
    dock.unmount();
  });

  it("holds a question's answers the same way, and nowhere else", () => {
    let held = true;
    const quick = mount(QuickAnswer, { item: question("q1", 1), held: () => held, onOpenForm: () => {} });
    const tap = () => quick.find((e) => typeof e.props.onClick === "function")!.props.onClick();
    tap();
    expect(answerQuestion).not.toHaveBeenCalled();
    held = false;
    tap();
    expect(answerQuestion).toHaveBeenCalledTimes(1);
  });
});

describe("a commit whose sheet was closed while it ran", () => {
  const props = (mode: "commit" | "ship" | null) => ({ agent: agent({ status: "idle" }), mode, onClose: () => {}, onDone });
  const onDone = vi.fn();
  const run = async (outcome: unknown) => {
    let finish!: (r: unknown) => void;
    commitWork.mockReturnValueOnce(new Promise((r) => (finish = r)));
    const sheet = mount(CommitSheet, props("ship"));
    sheet.find((e) => typeof e.props.onClick === "function" && e.props.variant === "primary")!.props.onClick();
    await tick();
    expect(commitWork).toHaveBeenCalled();
    sheet.update(props(null));
    finish(outcome);
    await tick();
    sheet.unmount();
  };

  it("says in a toast that the merge failed", async () => {
    await run({ kind: "conflict", committed: "abc1234", error: "Merge conflict in src/a.ts" });
    expect(pushToast).toHaveBeenCalledTimes(1);
    expect(pushToast.mock.calls[0][0]).toMatchObject({ tone: "warn", agentId: "a1", body: "Merge conflict in src/a.ts" });
    expect(onDone).toHaveBeenCalled();
  });

  it("says that nothing was committed because of secret-looking files", async () => {
    await run({ kind: "secrets", files: [".env", "key.pem"] });
    expect(pushToast.mock.calls[0][0]).toMatchObject({ tone: "warn", title: "Not committed: files look like secrets", body: ".env, key.pem" });
    expect(onDone).not.toHaveBeenCalled();
  });
});

describe("New agent's first message", () => {
  const typeAndLeave = (text: string, before: () => void = () => {}) => {
    const screen = mount(NewAgent, {});
    const body = () => screen.find((e) => e.type === "textarea");
    const box = { value: text, style: {}, scrollHeight: 20 };
    const input = body()!;
    (input.props.onInput ?? input.props.onChange)({ target: box, currentTarget: box });
    before();
    screen.unmount();
  };
  beforeEach(() => setState({ accounts: { acc: { id: "acc", provider: "claude", name: "Work", status: "ready" } } as never, projects: [] }));

  it("is kept when you leave right after typing", () => {
    typeAndLeave("build the thing");
    expect(localStorage.getItem(draftKey("new-agent"))).toBe("build the thing");
  });

  it("is not written back after unpairing", () => {
    typeAndLeave("private", purgeAllDrafts);
    expect(localStorage.getItem(draftKey("new-agent"))).toBeNull();
  });
});
