import { Effect, Schema } from "effect"
import { segments } from "@huntaway/a2ui"
import { Threads } from "../../threads/Threads.ts"
import { isLocal } from "../tool.ts"
import type { McpCaller } from "../tool.ts"
import { boardDefOf, opt, optStr, optStrArr, PLAN_READ, str } from "../toolHelpers.ts"
import { boardTool } from "./common.ts"

export const A2uiRules = boardDefOf(
  "a2ui_rules",
  "The rules for interactive replies: the board draws an A2UI Express block (between <a2ui> and </a2ui> lines) in your reply as UI the user " +
    "can click and fill in, and sends you what they chose as a message. Returns how to write one on this board, the Express language and every " +
    "component and function you can use. Read it before you write your first block in a thread.",
  {},
  Schema.String,
  PLAN_READ,
)

export const A2uiCheck = boardDefOf(
  "a2ui_check",
  "Check the interactive (A2UI Express) blocks of a reply before you send it, as the board will draw them, after the blocks already in your thread " +
    '(so surface("<id>", update=true) of an earlier surface checks too). Returns ok with the surfaces it draws, or the first error and which block it\'s in.',
  { text: str("The reply as you'll send it (with its <a2ui> … </a2ui> blocks), or one block's Express alone") },
  Schema.Struct({ ok: Schema.Boolean, blocks: opt(Schema.Finite), surfaces: optStrArr(), block: opt(Schema.Finite), error: optStr() }),
  PLAN_READ,
)

const loadA2ui = Effect.promise(() =>
  import("@huntaway/a2ui/express").then((m) => {
    const catalogs = m.boardCatalogs()
    return { catalogs, rules: m.rules(catalogs), check: m.check, transform: m.boardTransform }
  }),
)

export const a2uiTools = Effect.gen(function* () {
  const threads = yield* Threads
  const a2ui = yield* Effect.cached(loadA2ui)

  const earlierBlocks = Effect.fnUntraced(function* (caller: McpCaller) {
    if (!isLocal(caller)) return []
    const stored = yield* threads.stored(caller.task.id).pipe(Effect.orElseSucceed(() => ({ entries: [] })))
    return stored.entries.flatMap((e) =>
      e.item.type === "assistant_message" && e.item.parent_id === undefined
        ? segments(e.item.text).flatMap((s) => (s.kind === "a2ui" && s.closed ? [s.source] : []))
        : [],
    )
  })

  return {
    a2uiRules: boardTool(A2uiRules, () => Effect.map(a2ui, (a) => a.rules)),
    a2uiCheck: boardTool(A2uiCheck, (params, caller) =>
      Effect.gen(function* () {
        const a = yield* a2ui
        return a.check(params.text, a.catalogs, yield* earlierBlocks(caller), a.transform())
      }),
    ),
  }
})
