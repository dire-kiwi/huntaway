import { Effect, Layer } from "effect"
import { Tokens } from "../agents/Tokens.ts"
import { StackTitles } from "../agents/StackTitles.ts"
import { Worktrees } from "../git/Worktrees.ts"
import { ToolCalls } from "../mcp/ToolCalls.ts"
import { Permissions } from "../permissions/Permissions.ts"
import { Merges } from "../merge/Merges.ts"
import { Restack } from "../git/Restack.ts"
import { GhStacks } from "../github/GhStacks.ts"
import { Listening } from "../platform/Listening.ts"
import { Reviews } from "../review/Reviews.ts"
import { Runs } from "../runs/Runs.ts"
import { WorkflowEngine } from "../workflows/WorkflowEngine.ts"

export const RecoveryLive = Layer.effectDiscard(
  Effect.gen(function* () {
    const runs = yield* Runs
    const toolCalls = yield* ToolCalls
    const permissions = yield* Permissions
    const tokens = yield* Tokens
    const worktrees = yield* Worktrees
    const reviews = yield* Reviews
    const merges = yield* Merges
    yield* worktrees.recover
    yield* permissions.expireOrphans
    yield* runs.reattach
    yield* merges.reconcileAll
    yield* runs.startUnblocked(null)
    yield* reviews.reconcileAll
    yield* (yield* WorkflowEngine).resume
    yield* (yield* Restack).resume
    const ghStacks = yield* GhStacks
    yield* (yield* Listening).up.pipe(Effect.andThen(ghStacks.linkAll), Effect.forkScoped)
    yield* toolCalls.resume
    yield* tokens.countPending(null)
    yield* (yield* StackTitles).resume
  }).pipe(Effect.withSpan("Recovery"), Effect.annotateLogs({ module: "recovery" })),
)
