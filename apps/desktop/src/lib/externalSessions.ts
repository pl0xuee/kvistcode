import type { Agent } from "./types";

/** A provider session id is safe on a command line (mirrors the Rust check). */
const SAFE_ID = /^[A-Za-z0-9_-]{1,128}$/;

/**
 * Whether "Open in terminal" can reopen the agent's session in its provider's CLI: Kvistcode knows
 * the provider's own session id, the provider has such a command, and no turn is running (the CLI
 * would fork the session). The backend builds the command (`agent_resume_terminal`).
 */
export function canOpenInTerminal(agent: Pick<Agent, "provider" | "sessionId" | "status">): boolean {
  const id = agent.sessionId;
  if (!id || !SAFE_ID.test(id) || id.startsWith("-")) return false;
  if (agent.status === "working" || agent.status === "starting" || agent.status === "needs_permission") return false;
  return agent.provider === "claude" || agent.provider === "codex";
}
