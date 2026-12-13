import { Effect } from "effect"
import { Conflict, Invalid, NotFound, Session, Unavailable } from "@huntaway/contracts"
import type { ConflictReason } from "@huntaway/contracts"
import { Actor } from "../platform/Changes.ts"
import type { SendRefused } from "../runs/Runs.ts"

export const notFound = (what: string) => (e: { readonly id: string }) => Effect.fail(new NotFound({ what, id: e.id }))

export const taskNotFound = notFound("task")
export const projectNotFound = notFound("project")
export const profileNotFound = notFound("profile")
export const configNotFound = notFound("agent config")

export const actor: Effect.Effect<Actor, never, Session> = Effect.map(Session, (s) =>
  s.kind === "device" && s.device_id !== null ? { _tag: "Device", device_id: s.device_id } : Actor.user,
)

const conflicts: { readonly [R in SendRefused["reason"]]: ConflictReason | null } = {
  archived: "archived",
  merge_queued: "merging",
  already_running: "already_running",
  agent_running: "agent_running",
  nothing_queued: "changed_meanwhile",
  no_conversation: null,
  no_agents: null,
}

export const sendRefused = (e: SendRefused) => {
  const conflict = conflicts[e.reason]
  if (conflict !== null) return Effect.fail(new Conflict({ reason: conflict, detail: e.detail }))
  if (e.reason === "no_agents") return Effect.fail(new Unavailable({ what: "agents", reason: e.detail }))
  return Effect.fail(new Invalid({ field: "text", reason: e.detail }))
}
