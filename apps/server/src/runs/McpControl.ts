import { Context } from "effect"
import type { Effect } from "effect"
import type { RunId } from "@huntaway/contracts"
import type { ToolAudience } from "@huntaway/shared"
import type { BoardManifest } from "../agents/claude/launch.ts"
import type { Run } from "./Run.ts"

export interface McpMessage {
  readonly request_id: string
  readonly server_name: unknown
  readonly message: unknown
}

export class McpControl extends Context.Service<
  McpControl,
  {
    readonly handle: (run: Run, request: McpMessage) => Effect.Effect<void>
    readonly cancel: (run: Run, requestId: string) => Effect.Effect<void>
    readonly initializeLine: (run: RunId, audience: ToolAudience) => Effect.Effect<string>
    readonly manifest: (audience: ToolAudience) => Effect.Effect<BoardManifest>
    readonly isInitializeResponse: (requestId: string) => boolean
  }
>()("huntaway-server/runs/McpControl") {}
