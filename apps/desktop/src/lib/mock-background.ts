// Browser-mock stand-in for the `background_tasks` command: the background commands and helpers a
// mock agent started keep running for a while after its turn ended, then finish, with the wall
// clock. Never loaded inside Tauri (mock.ts is code-split).
import type { BackgroundTasks } from "./types";

/** Seconds after the first ask that each of an agent's tasks finishes. */
const PLANS: Record<string, { commands: number[]; helpers: number[]; monitors: number[] }> = {
  // "Watch the release CI run": `gh run watch` in the background plus a helper reviewing the diff.
  "a-ci": { commands: [150], helpers: [90], monitors: [] },
};

const starts = new Map<string, number>();

export function mockBackgroundStart(agentId: string, at = Date.now()) {
  starts.set(agentId, at);
}

export function mockBackgroundTasks(agentId: string, now = Date.now()): BackgroundTasks {
  const plan = PLANS[agentId];
  if (!plan) return { commands: 0, helpers: 0, monitors: 0 };
  if (!starts.has(agentId)) starts.set(agentId, now);
  const t = (now - (starts.get(agentId) ?? now)) / 1000;
  const left = (ends: number[]) => ends.filter((e) => t < e).length;
  return { commands: left(plan.commands), helpers: left(plan.helpers), monitors: left(plan.monitors) };
}
