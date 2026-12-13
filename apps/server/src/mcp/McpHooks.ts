import { Context, Effect, Layer } from "effect"
import type { CallId } from "@huntaway/contracts"
import type { Rule } from "@huntaway/shared"
import { Permissions } from "../permissions/Permissions.ts"
import type { PermissionsShape } from "../permissions/Permissions.ts"
import type { Run } from "../runs/Run.ts"
import { ToolError } from "./tool.ts"
import type { LocalCaller } from "./tool.ts"

export interface McpHooksShape {
  readonly callMade: (caller: LocalCaller) => Effect.Effect<void>
  readonly askRule: (caller: LocalCaller, name: string, input: unknown, rule: Rule | null) => Effect.Effect<unknown, ToolError>
  readonly cancelled: (run: Run, call: CallId) => Effect.Effect<void>
}

export const refuseAsk: McpHooksShape["askRule"] = (_caller, name, _input, rule) =>
  Effect.fail(
    ToolError.other(
      rule === null
        ? `${name} asks the user first, and this board can't ask the user yet, so it wasn't run.`
        : `The user's approval rules ask about ${name} (ask: ${rule.tool}), and this board can't ask the user yet, so it wasn't run.`,
    ),
  )

export const askRuleWith =
  (permissions: PermissionsShape): McpHooksShape["askRule"] =>
  (caller, name, input, rule) =>
    Effect.flatMap(permissions.askRule({ run: caller.run, call_id: caller.call_id }, name, input, rule), (decision) =>
      decision.behavior === "allow" ? Effect.succeed(decision.updatedInput) : Effect.fail(ToolError.other(decision.message)),
    )

export const cancelledWith =
  (permissions: PermissionsShape): McpHooksShape["cancelled"] =>
  (_run, call) =>
    permissions.expireFor({ _tag: "Call", call })

export class McpHooks extends Context.Service<McpHooks, McpHooksShape>()("huntaway-server/mcp/McpHooks") {
  static readonly layerNone = Layer.succeed(McpHooks, McpHooks.of({ callMade: () => Effect.void, askRule: refuseAsk, cancelled: () => Effect.void }))
  static readonly layerPermissions = Layer.effect(
    McpHooks,
    Effect.map(Permissions, (p) => McpHooks.of({ callMade: () => Effect.void, askRule: askRuleWith(p), cancelled: cancelledWith(p) })),
  )
}
