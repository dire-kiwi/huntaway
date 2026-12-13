import { Context, Effect, Layer } from "effect"
import { Permissions } from "../../permissions/Permissions.ts"
import type { LocalCaller } from "../tool.ts"

export interface CommandInput {
  readonly command: string
  readonly cwd: string
  readonly description: string
}
export type CommandAnswer = { readonly allowed: true } | { readonly allowed: false; readonly message: string | null }

export class CommandApproval extends Context.Service<
  CommandApproval,
  { readonly ask: (caller: LocalCaller, input: CommandInput) => Effect.Effect<CommandAnswer> }
>()("huntaway-server/mcp/wait/CommandApproval") {
  static readonly layerNone = Layer.succeed(
    CommandApproval,
    CommandApproval.of({ ask: () => Effect.succeed({ allowed: false, message: "this board can't ask the user yet" }) }),
  )
  static readonly layerPermissions = Layer.effect(
    CommandApproval,
    Effect.map(Permissions, (permissions) =>
      CommandApproval.of({
        ask: (caller, input) =>
          Effect.map(permissions.ask({ run: caller.run, call_id: caller.call_id }, { tool_name: "Bash", input, tool_use_id: null }), (d): CommandAnswer =>
            d.behavior === "allow" ? { allowed: true } : { allowed: false, message: d.message },
          ),
      }),
    ),
  )
}
