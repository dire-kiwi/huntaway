import { Effect, Layer } from "effect"
import { requestId } from "../../agents/codex/requests.ts"
import { AgentRequests } from "../../runs/AgentRequests.ts"
import { BOARD_SERVER } from "../tool.ts"
import { controlCallId, ToolCalls } from "../ToolCalls.ts"

export const McpCodexRegistered = Layer.effectDiscard(
  Effect.gen(function* () {
    const toolCalls = yield* ToolCalls
    yield* (yield* AgentRequests).registerCodex("tool", {
      handle: (run, request, call) =>
        Effect.flatMap(requestId(request.id), (id) =>
          toolCalls.call({
            call_id: controlCallId(run.id, id),
            run: run.id,
            server: BOARD_SERVER,
            tool: call.tool,
            args: call.args,
            answer: { request_id: id, rpc_id: request.id, codex: true },
          }),
        ).pipe(Effect.asVoid, Effect.annotateLogs({ module: "mcp" })),
    })
  }),
)
