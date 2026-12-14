import { Effect, FileSystem } from "effect"
import { SqlClient } from "effect/sql"
import { ProjectId, TaskId } from "@huntaway/contracts"
import type { ThreadKindFields } from "@huntaway/contracts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { jsonText } from "../claude/tools.ts"
import type { PromptTask } from "../prompts/context.ts"

export type PromptThread = PromptTask & ThreadKindFields

const baseThread: PromptThread = {
  id: TaskId.make("t1"),
  kind: "task",
  task_type: null,
  project_id: ProjectId.make("pr"),
  parent_id: null,
  group_name: null,
  pen_id: null,
  labels: [],
  work_dir: null,
  use_worktree: true,
  number: 7,
  title: "Fix it",
  description: "It's broken.",
  worktree_path: null,
  branch: null,
  base_branch: null,
  start_from: null,
  merges_into: null,
  github_stack: null,
  external_links: [],
  session_id: null,
}
export const promptThread = (o: Partial<PromptThread> = {}): PromptThread => ({ ...baseThread, ...o })

export const skillMd = (name: string, description = "d", extra = "") =>
  `---\nname: ${name}\ndescription: ${description}\n${extra}---\n${extra === "" ? `\nUse ${name}.\n` : ""}`

export const writeFile = (path: string, content: string) =>
  Effect.flatMap(FileSystem.FileSystem, (fs) =>
    fs.makeDirectory(path.slice(0, path.lastIndexOf("/")), { recursive: true }).pipe(Effect.andThen(fs.writeFileString(path, content))),
  ).pipe(Effect.orDie)

export const errorTag = <A, E extends { readonly _tag: string }, R>(effect: Effect.Effect<A, E, R>) => Effect.map(Effect.flip(effect), (e) => e._tag)

export const insertTask = (fields: Record<string, string | number | null>) =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    const n = (yield* sql<{ readonly n: number }>`SELECT COUNT(*) + 1 AS n FROM tasks`)[0]?.n ?? 1
    const id = typeof fields["id"] === "string" ? fields["id"] : `t-${String(fields["title"] ?? "x")}-${n}`
    yield* sql`INSERT INTO tasks ${sql.insert({ id, title: id, number: n + 100, last_activity_at: "", created_at: "", updated_at: "", ...fields })}`
    return (yield* (yield* TaskRepo).get(id)) ?? (yield* Effect.die(`no task ${id}`))
  }).pipe(Effect.orDie)

export const tokenResult = (session: string, models: unknown) => jsonText({ type: "result", subtype: "success", session_id: session, modelUsage: models })
export const opusUsage = (inputTokens: number, outputTokens: number, cacheReadInputTokens: number, costUSD: number) => ({
  inputTokens,
  outputTokens,
  cacheReadInputTokens,
  cacheCreationInputTokens: 10,
  costUSD,
  thinkingTokens: 1,
})
export const opusSplitUsage = (output: number, w1h: number, w5m: number) => ({
  ...opusUsage(1, output, 100, 0.1),
  cacheCreationInputTokens: w1h + w5m,
  cacheCreationEphemeral1hInputTokens: w1h,
  cacheCreationEphemeral5mInputTokens: w5m,
})
export const assistantReply = (id: string, model: string, input_tokens: number, output_tokens: number, parent_tool_use_id: string | null = null) =>
  jsonText({
    type: "assistant",
    parent_tool_use_id,
    message: {
      id,
      model,
      content: [{ type: "text", text: "…" }],
      usage: { input_tokens, output_tokens, cache_read_input_tokens: 100, cache_creation_input_tokens: 0 },
    },
  })
export const initLine = () => jsonText({ type: "system", subtype: "init", session_id: "s1" })
const tu = ([inputTokens, cachedInputTokens, outputTokens]: readonly [number, number, number]) => ({
  inputTokens,
  cachedInputTokens,
  outputTokens,
  totalTokens: inputTokens + outputTokens,
})
export const codexUsage = (threadId: string, total: readonly [number, number, number], last: readonly [number, number, number]) =>
  jsonText({ method: "thread/tokenUsage/updated", params: { threadId, tokenUsage: { total: tu(total), last: tu(last) } } })
export const near = (a: number | null | undefined, b: number) => a != null && Math.abs(a - b) < 1e-9
