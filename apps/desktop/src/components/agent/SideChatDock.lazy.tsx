// The web build's SideChatDock (vite.config.ts `lazySwaps`): the markdown stack loads with the first
// side-chat answer instead of with the app. The desktop app imports ./SideChatDock directly.
import { lazy, memo, Suspense } from "react";
import { useSideChat } from "@/store/sideChat";

const Dock = lazy(() => import("./SideChatDock").then((m) => ({ default: m.SideChatDock })));

export const SideChatDock = memo(function SideChatDock({ agentId }: { agentId: string }) {
  const any = useSideChat((s) => (s.byAgent[agentId]?.length ?? 0) > 0);
  if (!any) return null;
  return (
    <Suspense fallback={null}>
      <Dock agentId={agentId} />
    </Suspense>
  );
});
