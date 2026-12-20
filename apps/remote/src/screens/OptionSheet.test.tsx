import type { ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderToString } from "@/test/render";
import type { Agent } from "@/lib/types";

// One persistent state slot per useState call, so a re-render sees what the last one set.
let slots: unknown[] = [];
let cursor = 0;
let sets = 0;
vi.mock("react", async (importOriginal) => {
  const m = await importOriginal<typeof import("react")>();
  return {
    ...m,
    memo: (c: unknown) => c,
    useState: (init: unknown) => {
      const i = cursor++;
      if (!(i in slots)) slots[i] = init;
      return [
        slots[i],
        (v: unknown) => {
          sets++;
          slots[i] = v;
        },
      ];
    },
    useRef: (v: unknown) => ({ current: v }),
    useEffect: () => {},
  };
});
vi.mock("@/components/Icon", () => ({ Icon: () => null, Spinner: () => null }));
vi.mock("@/components/Identity", () => ({ AccountDot: () => null }));
vi.mock("@/components/Sheet", () => ({
  Sheet: ({ open, title, children }: { open: boolean; title: string; children: ReactNode }) => (
    <div data-open={String(open)} data-title={title}>
      {children}
    </div>
  ),
}));
vi.mock("@/lib/controller", () => ({}));
vi.mock("@/lib/router", () => ({ navigate: () => {} }));
vi.mock("@/lib/confirm", () => ({ confirmAction: vi.fn() }));
vi.mock("@/lib/removeAgents", () => ({ confirmDeleteAgent: vi.fn() }));
vi.mock("@/lib/store", () => ({ useStore: (select: (s: unknown) => unknown) => select({ busy: {}, accounts: {} }) }));

const { OptionSheet } = await import("./AgentControls");

const agent = {
  id: "a1",
  provider: "claude",
  configOptions: [
    {
      id: "mode",
      name: "Mode",
      category: "mode",
      currentValue: "default",
      options: [
        { value: "default", name: "Default" },
        { value: "acceptEdits", name: "Accept edits" },
      ],
    },
  ],
} as unknown as Agent;

/** Renders like Preact does: again while the render itself set state, at most 25 times. */
function render(optionId: string | null) {
  let out = "";
  for (let n = 0; n < 25; n++) {
    cursor = 0;
    const before = sets;
    out = renderToString(<OptionSheet agent={agent} optionId={optionId} onClose={() => {}} />);
    if (sets === before) return { out, settled: true };
  }
  return { out, settled: false };
}

describe("OptionSheet", () => {
  beforeEach(() => {
    slots = [];
    sets = 0;
  });

  it("opens on the permission option without re-rendering forever", () => {
    // Mounted closed, then opened: the permission option is rebuilt on every render.
    expect(render(null).settled).toBe(true);
    const { out, settled } = render("mode");
    expect(settled).toBe(true);
    expect(out).toContain('data-open="true"');
    expect(out).toContain('data-title="Permissions"');
    expect(out).toContain("Ask first");
  });

  it("keeps its content while it closes", () => {
    render("mode");
    const { out, settled } = render(null);
    expect(settled).toBe(true);
    expect(out).toContain('data-open="false"');
    expect(out).toContain("Ask first");
  });
});
