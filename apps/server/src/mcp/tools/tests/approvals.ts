import { assert } from "@effect/vitest"
import { Effect, Fiber } from "effect"
import { SecureRandom } from "effect/crypto"
import type { Approval, PermissionAnswer, RequestId } from "@huntaway/contracts"
import type { FakeAgent } from "@huntaway/testing"
import { Permissions } from "../../../permissions/Permissions.ts"
import { callServer } from "./board.ts"

export const asked = (id: string) =>
  Effect.gen(function* () {
    const p = yield* Permissions
    const req = yield* p.asking(id)
    return (yield* p.approvals).find((a) => a.request_id === req) ?? assert.fail(`no approval ${req}`)
  })

export const answer = (req: RequestId, allow: boolean, extra: Partial<PermissionAnswer> = {}) =>
  Effect.flatMap(Permissions, (p) => p.answer(req, { decision: allow ? "allow" : "deny", ...extra }, "user")).pipe(Effect.orDie)

const answeredOn = (
  server: "huntaway" | "settings",
  agent: FakeAgent,
  tool: string,
  args: unknown,
  allow: boolean,
  id?: string,
  extra: Partial<PermissionAnswer> = {},
) =>
  Effect.gen(function* () {
    const callId = id ?? (yield* (yield* SecureRandom.SecureRandom).uuidV4())
    const running = yield* Effect.forkChild(callServer(agent, server, tool, args, callId))
    const approval = yield* asked(callId)
    yield* answer(approval.request_id, allow, extra)
    return { result: yield* Fiber.join(running), approval }
  })

export const answered = (agent: FakeAgent, tool: string, args: unknown, id: string, allow: boolean, extra: Partial<PermissionAnswer> = {}) =>
  answeredOn("huntaway", agent, tool, args, allow, id, extra)
export const settingsAnswered = (agent: FakeAgent, tool: string, args: unknown, allow: boolean, id?: string) =>
  answeredOn("settings", agent, tool, args, allow, id)

export const settingsAsked = (agent: FakeAgent, tool: string, args: unknown, allow: boolean) =>
  Effect.gen(function* () {
    const id = yield* (yield* SecureRandom.SecureRandom).uuidV4()
    const running = yield* Effect.forkChild(callServer(agent, "settings", tool, args, id))
    const request = yield* Effect.flatMap(Permissions, (p) => p.asking(id))
    yield* answer(request, allow)
    return { result: yield* Fiber.join(running), request }
  })

export const forkAndAsk = (server: "huntaway" | "settings", agent: FakeAgent, tool: string, args: unknown, id: string) =>
  Effect.andThen(
    Effect.forkChild(callServer(agent, server, tool, args, id)),
    Effect.map(asked(id), (a) => a.request_id),
  )

export const input = (a: Approval): unknown => a.input
export const pendingApprovals = Effect.map(
  Effect.flatMap(Permissions, (p) => p.approvals),
  (all) => all.filter((a) => a.status === "pending").length,
)
