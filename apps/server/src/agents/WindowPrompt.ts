import { Context, Effect, Layer, Schema } from "effect"
import { DataDir } from "../platform/DataDir.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import type { AgentConfigRow } from "../profiles/AgentConfigRepo.ts"
import { claudeCallEnv } from "./configEnv.ts"

const SYSTEM_PROMPT = "Reply with only the word OK."
const PROMPT = "OK"

export class WindowPromptFailed extends Schema.TaggedError<WindowPromptFailed, { readonly brand: unique symbol }>()("WindowPromptFailed", {
  reason: Schema.String,
}) {}

export interface PromptOutput {
  readonly stdout: string
  readonly error: string | null
}

export class WindowPrompt extends Context.Service<
  WindowPrompt,
  { readonly send: (config: AgentConfigRow) => Effect.Effect<PromptOutput, WindowPromptFailed> }
>()("huntaway-server/agents/WindowPrompt") {
  static readonly layer = Layer.effect(
    WindowPrompt,
    Effect.gen(function* () {
      const proc = yield* Proc
      const server = yield* ServerConfig
      const dataDir = yield* DataDir
      const args = [
        "-p",
        "--model",
        "haiku",
        "--output-format",
        "stream-json",
        "--verbose",
        "--tools",
        "",
        "--strict-mcp-config",
        "--no-session-persistence",
        "--disable-slash-commands",
        "--system-prompt",
        SYSTEM_PROMPT,
      ]
      const send = Effect.fn("WindowPrompt.send")(function* (config: AgentConfigRow) {
        const out = yield* proc
          .run(server.claudeBin, args, {
            cwd: dataDir.root,
            env: { ...server.agentEnv, ...claudeCallEnv(config, null, server.home) },
            stdin: PROMPT,
            timeout: "60 seconds",
          })
          .pipe(Effect.mapError((e) => new WindowPromptFailed({ reason: `failed to run claude: ${e.reason}` })))
        return {
          stdout: out.stdout,
          error: out.code === 0 ? null : `claude exited with exit status: ${out.code}: ${out.stderr.trim()}`,
        } satisfies PromptOutput
      })
      return WindowPrompt.of({ send })
    }),
  )

  static readonly layerNone = Layer.succeed(
    WindowPrompt,
    WindowPrompt.of({ send: () => Effect.fail(new WindowPromptFailed({ reason: "no window prompts in tests" })) }),
  )
}
