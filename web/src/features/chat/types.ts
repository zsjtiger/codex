import type { ToolUse } from "./state/toolUses";

/** A suggestion of what to write next: ready to use or unavailable. */
export type Prediction = { status: "ready"; text: string } | { status: "failed" };

export interface SendOptions {
  model?: string;
  effort?: string;
  attachment_ids?: string[];
  /** Skills chosen with "/name" in the composer; their instructions apply to this turn. */
  skill_ids?: string[];
}

/** What Codex is doing in one turn while it runs: its reasoning and the steps it has taken. */
export interface Activity {
  reasoning: string;
  steps: ToolUse[];
}

export interface Approval {
  requestId: string;
  threadId: string;
  method: string;
  params: Record<string, unknown>;
}
