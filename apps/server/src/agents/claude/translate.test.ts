import { assert, describe, it } from "@effect/vitest"
import { applyEvents, initialState, TaskId, Timestamp } from "@huntaway/contracts"
import type { Item, NewEvent, RequestResolution, SavedEvent, Snapshot, ThreadRequest, ToolCall } from "@huntaway/contracts"
import { Result } from "effect"
import { decodeLine } from "./lines.ts"
import { ASK_USER, EXIT_PLAN, type Prompt, requestForPrompt } from "./requests.ts"
import { jsonText, RESULT_MAX_BYTES, truncate } from "./tools.ts"
import { emptyState, isForeignResult, type ItemMeta, type LineEffect, observe, resultError, stateFromItems, translate, type TurnFacts } from "./translate.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)
const thread = TaskId.make("t")
const atOf = (id: number) => Timestamp.make(`2026-11-01T00:00:${String(id % 60).padStart(2, "0")}.000Z`)

type Write =
  | { readonly _tag: "Line"; readonly id: number; readonly raw: unknown; readonly turn?: TurnFacts }
  | { readonly _tag: "Board"; readonly events: ReadonlyArray<NewEvent> }
  | { readonly _tag: "Prompt"; readonly prompt: Prompt; readonly resolution?: RequestResolution }

type Obj = Readonly<Record<string, unknown>>
const msg = (id: number, raw: unknown, turn?: TurnFacts): Write => ({ _tag: "Line", id, raw, ...(turn === undefined ? {} : { turn }) })
const txt = (text: string) => ({ type: "text", text })
const use = (id: string, name: string, input: Obj = {}) => ({ type: "tool_use", id, name, input })
const res = (tool_use_id: string, content: unknown, is_error?: boolean) => ({ type: "tool_result", tool_use_id, content, ...(is_error ? { is_error } : {}) })
const asst = (id: number, content: ReadonlyArray<unknown>, parent: string | null = null) =>
  msg(id, { type: "assistant", message: { content }, parent_tool_use_id: parent, session_id: "s1" })
const usr = (id: number, content: ReadonlyArray<unknown>, parent: string | null = null) =>
  msg(id, { type: "user", message: { content }, parent_tool_use_id: parent, session_id: "s1" })
const tool = (id: number, cid: string, name: string, input: Obj = {}, parent: string | null = null) => asst(id, [use(cid, name, input)], parent)
const tres = (id: number, cid: string, content: unknown, parent: string | null = null, isErr?: boolean) => usr(id, [res(cid, content, isErr)], parent)
const bTool = (id: number, command: string, parent: string | null = null) => tool(id, "c", "Bash", { command }, parent)
const sys = (id: number, subtype: string, fields: Obj = {}) => msg(id, { type: "system", subtype, ...fields })
const result = (id: number, fields: Obj, turn?: TurnFacts) => msg(id, { type: "result", ...fields }, turn)
const userMsg = (id: number, text: string, extra: Partial<Extract<Item, { type: "user_message" }>> = {}): Write => ({
  _tag: "Board",
  events: [{ type: "item.added", item: { id: `legacy:${id}`, type: "user_message", text, created_at: atOf(id), ...extra } }],
})
const prm = (prompt: Omit<Prompt, "id"> & { readonly id: string }, resolution?: RequestResolution): Write => ({
  _tag: "Prompt",
  prompt,
  ...(resolution ? { resolution } : {}),
})
const bashPrm = (id: string, command: string, resolution?: RequestResolution) =>
  prm({ id, tool_name: "Bash", input: { command }, tool_use_id: "c" }, resolution)
const agentStart = (id: number, task_id: string, tool_use_id: string, extra: Obj = {}) =>
  sys(id, "task_started", { task_type: "local_agent", task_id, tool_use_id, ...extra })
const tUpd = (id: number, task_id: string, status: string) => sys(id, "task_updated", { task_id, patch: { status } })
const tNote = (id: number, task_id: string, status: string, extra: Obj = {}) => sys(id, "task_notification", { task_id, status, ...extra })
const bash = (id: number, session: string, command: string) =>
  msg(id, { type: "assistant", session_id: session, message: { content: [use("c", "Bash", { command })] } })
const bashDenied = (id: number, session: string) => msg(id, { type: "user", session_id: session, message: { content: [res("c", "Denied", true)] } })
const cb = (id: number, parent?: string) =>
  sys(id, "compact_boundary", { ...(parent ? { parent_tool_use_id: parent } : {}), compact_metadata: { trigger: "auto" } })
const synth = (id: number, content: string, parent?: string) =>
  msg(id, { type: "user", isSynthetic: true, ...(parent ? { parent_tool_use_id: parent } : {}), message: { content } })

const run = (writes: ReadonlyArray<Write>, rebuildAt?: number) => {
  let state = emptyState
  let snapshot: Snapshot = initialState({ id: thread, harness: "claude", status: "idle", created_at: atOf(0) })
  const metas = new Map<string, ItemMeta>()
  const codes: Array<string> = []
  const effects: Array<ReadonlyArray<LineEffect>> = []
  const made: Array<ReadonlyArray<NewEvent>> = []
  const append = (events: ReadonlyArray<NewEvent>) => {
    for (const e of events) snapshot = applyEvents(snapshot, [{ ...e, thread_id: thread, seq: snapshot.seq + 1 } satisfies SavedEvent])
  }
  const push = (ev: ReadonlyArray<NewEvent>, ef: ReadonlyArray<LineEffect>) => {
    made.push(ev)
    effects.push(ef)
  }
  writes.forEach((w, i) => {
    if (i === rebuildAt) state = stateFromItems(snapshot.items, snapshot.requests, (id) => metas.get(id))
    if (w._tag === "Board") {
      append(w.events)
      state = observe(state, w.events)
      return push(w.events, [])
    }
    if (w._tag === "Prompt") {
      const r = requestForPrompt(state, w.prompt)
      state = r.state
      codes.push(...r.warnings.map((x) => x.code))
      const ev: Array<NewEvent> = r.request === null ? [] : [{ type: "request.opened", request: r.request }]
      if (r.request !== null && w.resolution !== undefined) ev.push({ type: "request.resolved", request_id: r.request.id, resolution: w.resolution })
      append(ev)
      state = observe(state, ev)
      return push(ev, [])
    }
    const line = decodeLine(jsonText(w.raw))
    if (Result.isFailure(line)) return push([], [])
    const t = translate(state, line.success, { writeNo: w.id, at: atOf(w.id), ...(w.turn === undefined ? {} : { turn: w.turn }) })
    state = t.state
    append(t.events)
    for (const [id, meta] of t.metas) metas.set(id, meta)
    codes.push(...t.warnings.map((x) => x.code))
    push(t.events, t.effects)
  })
  return { items: snapshot.items, requests: snapshot.requests, metas, codes, effects, made, state }
}

type Converted = ReturnType<typeof run>
const convert = (writes: ReadonlyArray<Write>, rebuilds = true): Converted => {
  const c = run(writes)
  if (rebuilds) {
    for (let i = 0; i <= writes.length; i++) {
      const r = run(writes, i)
      eq([r.items, r.requests, [...r.metas]], [c.items, c.requests, [...c.metas]], `rebuilt before write ${i}`)
    }
  }
  return c
}
const noRebuild = (writes: ReadonlyArray<Write>) => convert(writes, false)
const byId = (c: Converted): Readonly<Record<string, Item>> => Object.fromEntries(c.items.map((i) => [i.id, i]))
const call = (c: Converted, id: string): ToolCall => {
  const item = byId(c)[id]
  assert.isDefined(item, id)
  return item?.type === "tool_call" ? item : assert.fail(`${id} is not a tool call`)
}
const reqsById = (c: Converted): Readonly<Record<string, ThreadRequest>> => Object.fromEntries(c.requests.map((r) => [r.id, r]))
const noticeOf = (c: Converted, id: string) => {
  const i = byId(c)[id]
  return i?.type === "notice" ? i : undefined
}
const compOf = (c: Converted, id: string) => {
  const i = byId(c)[id]
  return i?.type === "compaction" ? i : undefined
}
const statusOf = (c: Converted, ...ids: ReadonlyArray<string>) => ids.map((id) => call(c, id).status)
const effectsOf = (raw: unknown, turn?: TurnFacts) => run([msg(1, raw, turn)]).effects[0]
const stream = (event: unknown, parent: string | null = null) => ({ type: "stream_event", event, parent_tool_use_id: parent, session_id: "s1" })
const resultLine = (fields: Readonly<Record<string, unknown>>) => {
  const d = decodeLine(jsonText({ type: "result", ...fields }))
  return Result.isSuccess(d) && d.success.type === "result" ? d.success : assert.fail("not a result line")
}

describe("translate", () => {
  it("converts a turn and is deterministic", () => {
    const c = convert([
      userMsg(1, "Fix the test", { metadata: { auto: true } }),
      asst(2, [{ type: "thinking", thinking: "Hmm" }, txt("Looking"), use("tu1", "Bash", { command: "cargo test" })]),
      tres(3, "tu1", [txt("ok")]),
      asst(4, [txt("  ")]),
      userMsg(5, "and the docs", { steered: true }),
      result(6, { subtype: "success", is_error: false, duration_ms: 1200, num_turns: 3, total_cost_usd: 0.5 }, { cost: 0.5, stopping: false, compact: false }),
    ])
    const [items, tu1] = [byId(c), call(c, "tu1")]
    const ids = c.items.map((i) => i.id)
    eq(ids, ["legacy:1", "legacy:2:0", "legacy:2:1", "tu1", "legacy:5", "legacy:6"])
    eq([items["legacy:2:0"]?.type, tu1.status, tu1.kind, tu1.command, tu1.result], ["reasoning", "completed", "shell", "cargo test", { content: "ok" }])
    const turnMeta = { subtype: "success", num_turns: 3, total_cost_usd: 0.5 }
    eq(items["legacy:6"], { id: "legacy:6", type: "turn_result", ok: true, created_at: atOf(6), duration_ms: 1200, metadata: turnMeta })
    eq([c.made[3], c.codes, c.metas.get("tu1"), c.state.session], [[], [], { session: "s1" }, "s1"])
    const same = [userMsg(1, "hi"), asst(2, [txt("hello")])]
    eq(run(same).made, run(same).made)
  })

  it("subagents, background subagents, and forked skills", () => {
    const agMeta = { agentId: "a1", agentType: "Explore", totalToolUseCount: 1, status: "completed" }
    const c = convert([
      tool(1, "ag", "Agent", { description: "Look around", prompt: "Look", model: "haiku" }),
      agentStart(2, "k1", "ag", { subagent_type: "Explore" }),
      usr(3, [txt("Look")], "ag"),
      tool(4, "rd", "Read", { file_path: "/a" }, "ag"),
      tres(5, "rd", "text", "ag"),
      sys(6, "task_progress", { task_id: "k1", description: "Reading /a", usage: { tool_uses: 1 } }),
      tNote(7, "k1", "completed"),
      msg(8, { type: "user", message: { content: [res("ag", "Found it")] }, tool_use_result: agMeta }),
      tool(9, "sh", "Bash", { command: "ls" }),
      sys(10, "task_started", { task_type: "local_bash", task_id: "k2", tool_use_id: "sh" }),
      tNote(11, "k2", "completed"),
      tres(12, "sh", "a"),
      usr(13, [txt("[Request interrupted by user]")], "ag"),
    ])
    const [ag, rd, n] = [call(c, "ag"), call(c, "rd"), noticeOf(c, "legacy:13")]
    eq([ag.kind, ag.title, rd.parent_id, rd.path, n?.code, n?.parent_id], ["subagent", "Look around", "ag", "/a", "interrupted", "ag"])
    eq(ag.subagent, { status: "completed", agent_type: "Explore", model: "haiku", activity: "Reading /a", tool_uses: 1, ended_at: atOf(7) })
    for (const i of [2, 9, 10]) eq(c.made[i], [], `line ${i + 1}`)
    eq([c.codes, c.metas.get("ag"), c.metas.get("sh")], [[], { session: "s1", subagent_task: "k1" }, { session: "s1", shown_tasks: ["k2"] }])

    const bgC = convert([
      tool(1, "bg", "Agent", { description: "Away", run_in_background: true }),
      agentStart(2, "k1", "bg", { is_backgrounded: true }),
      tres(3, "bg", "Async agent launched successfully"),
      tNote(4, "k1", "completed", { summary: "Done away" }),
      tool(5, "bg2", "Agent", { description: "Lost" }),
      agentStart(6, "k2", "bg2", { is_backgrounded: true }),
      tres(7, "bg2", "Async agent launched successfully"),
    ])
    const [bg, bg2] = [call(bgC, "bg"), call(bgC, "bg2")]
    eq([bg.status, bg.result?.content], ["completed", "Async agent launched successfully"])
    eq(bg.subagent, { status: "completed", background: true, summary: "Done away", ended_at: atOf(4) })
    eq([bg2.status, bg2.subagent, bgC.codes], ["completed", { status: "running", background: true }, []])

    const skC = convert([
      tool(1, "sk", "Skill", { skill: "review" }),
      agentStart(2, "k1", "sk", { description: "Review it" }),
      asst(3, [txt("Reviewing")], "sk"),
      tres(4, "sk", "Reviewed"),
    ])
    const sk = call(skC, "sk")
    eq([sk.kind, sk.title, sk.subagent?.status, sk.metadata], ["subagent", "Review it", "completed", { description: "Review it" }])
    eq([byId(skC)["legacy:3:0"]?.parent_id, skC.codes], ["sk", []])
  })

  it("prompts become requests, linked to their calls", () => {
    const qIn = { questions: [{ question: "Which?", header: "Pick", options: [{ label: "A" }, { label: "B", description: "b" }], multiSelect: true }] }
    const c = convert([
      tool(1, "ag", "Task"),
      prm({ id: "r1", tool_name: "Bash", input: { command: "rm -rf x" }, tool_use_id: "rm" }, { outcome: "deny", message: "No" }),
      tool(3, "rm", "Bash", { command: "rm -rf x" }, "ag"),
      tres(4, "rm", "No", "ag", true),
      prm({ id: "r2", tool_name: EXIT_PLAN, input: { plan: "# Plan" }, tool_use_id: "pl" }),
      prm({ id: "r3", tool_name: ASK_USER, input: qIn }),
      prm({ id: "r4", tool_name: "Write", input: { file_path: "/f" } }),
      prm({ id: "r5", tool_name: "delete_task", kind: "delete_task", input: { task: "X-1" } }),
      prm({ id: "r6", tool_name: "mcp__gh__pr_merge", input: {} }),
      prm({ id: "r7", tool_name: ASK_USER, input: { questions: [] } }),
    ])
    const r = reqsById(c)
    const [r1, r2, r3] = [r["r1"], r["r2"], r["r3"]]
    eq(r1?.type === "permission" ? [r1.kind, r1.title, r1.tool_call_id, r1.parent_id] : [], ["shell", "rm -rf x", "rm", "ag"])
    eq([r1?.resolution, call(c, "rm").status], [{ outcome: "deny", message: "No" }, "denied"])
    eq(r2?.type === "plan" ? [r2.plan, r2.tool_call_id] : [], ["# Plan", "pl"])
    const opts = [{ label: "A" }, { label: "B", description: "b" }]
    const qWant = { id: "Which?", question: "Which?", header: "Pick", options: opts, multi_select: true, allow_other: true }
    eq(r3?.type === "question" ? r3.questions : [], [qWant])
    const perms = ["r4", "r5", "r6"].map((id) => (r[id]?.type === "permission" ? [r[id].kind, r[id].name, r[id].server, r[id].title] : []))
    eq(perms, [
      ["edit", "Write", undefined, "/f"],
      ["app", "delete_task", undefined, "delete_task"],
      ["mcp", "pr_merge", "gh", "pr_merge"],
    ])
    eq([r["r7"], c.codes], [undefined, ["empty_question"]])

    const late = convert([bTool(1, "ls"), bashPrm("r", "ls")])
    eq(late.requests, [{ id: "r", type: "permission", tool_call_id: "c", kind: "shell", name: "Bash", input: { command: "ls" }, title: "ls" }])
  })

  it("compaction, model fallback (HE-59), and Code Mode notices (HE-107)", () => {
    const c = convert([
      sys(1, "compact_boundary", { compact_metadata: { trigger: "manual", pre_tokens: 1234, post_tokens: 120 } }),
      synth(2, "Summary so far"),
      result(3, { subtype: "success", is_error: false, num_turns: 0 }, { cost: 0.01, stopping: false, compact: true }),
      result(4, { subtype: "error_during_execution", is_error: true }, { cost: 0, stopping: true, compact: false }),
      result(5, { subtype: "error_max_turns", is_error: true }),
    ])
    const items = byId(c)
    const comp = {
      id: "legacy:1",
      type: "compaction",
      trigger: "manual",
      tokens_before: 1234,
      summary: "Summary so far",
      created_at: atOf(1),
      metadata: { post_tokens: 120 },
    }
    eq(items["legacy:1"], comp)
    eq([items["legacy:3"]?.metadata, c.metas.get("legacy:3")], [{ subtype: "success", num_turns: 0, total_cost_usd: 0.01 }, { compact: true }])
    const [stopped, failed] = [items["legacy:4"], items["legacy:5"]]
    eq(stopped?.type === "turn_result" ? [stopped.ok, stopped.interrupted, stopped.error] : [], [false, true, undefined])
    eq(c.effects[3], [{ _tag: "TurnEnded", error: 'run ended with "error_during_execution"', interrupted: true, usageLimit: false }])
    eq(failed?.type === "turn_result" ? [failed.error, failed.metadata] : [], ["error_max_turns", { subtype: "error_max_turns", total_cost_usd: 0 }])
    eq(c.effects[0], [{ _tag: "Compacted", metadata: { trigger: "manual", pre_tokens: 1234, post_tokens: 120 } }])

    const fb = { original_model: "claude-opus-5-5", fallback_model: "claude-opus-4-8", content: "Opus 4.8 is answering instead." }
    const m = convert([
      sys(1, "model_refusal_fallback", { scope: "session", ...fb }),
      msg(2, { type: "assistant", session_id: "s1", message: { model: "claude-opus-4-8", content: [txt("On it")] } }),
      sys(3, "model_refusal_fallback", { scope: "local", ...fb }),
      sys(4, "model_fallback", { original_model: "claude-opus-5-5", fallback_model: "claude-sonnet-4-5-20250929" }),
      msg(5, { type: "assistant", session_id: "s1", message: { model: "<synthetic>", content: [txt("API Error")] } }),
    ])
    const warnText = "Opus 5.5's safeguards flagged this session, so Opus 4.8 answers it from here."
    eq(byId(m)["legacy:1"], { id: "legacy:1", type: "notice", level: "warning", text: warnText, created_at: atOf(1), detail: "Opus 4.8 is answering instead." })
    eq(m.effects[0], [{ _tag: "ModelFallback", from: "claude-opus-5-5", to: "claude-opus-4-8", reason: "refusal" }])
    const answered = m.effects[1]?.filter((e) => e._tag === "ModelAnswered")
    eq(answered, [{ _tag: "ModelAnswered", model: "claude-opus-4-8" }])
    is(noticeOf(m, "legacy:3")?.text, "Opus 5.5's safeguards stopped a subagent's answer, so Opus 4.8 answered it.")
    is(noticeOf(m, "legacy:4")?.text, "Opus 5.5 failed, so Sonnet 4.5 answers this turn.")
    eq(m.effects[3], [{ _tag: "ModelFallback", from: "claude-opus-5-5", to: "claude-sonnet-4-5-20250929", reason: "error" }])
    eq([m.effects[2], m.effects[4]?.some((e) => e._tag === "ModelAnswered"), m.codes], [[], false, []])

    const refused = "Code Mode (experimental) isn't available: for now claude -p and Agent SDK apps get it only on the Anthropic API."
    const cm = convert([
      sys(1, "notification", { key: "code-mode-opt-in", text: refused, priority: "high", color: "warning" }),
      sys(2, "notification", { key: "code-mode-opt-in", text: "Code Mode is on." }),
      sys(3, "notification", { key: "something-else", text: "Not for the thread", color: "warning" }),
    ])
    eq(byId(cm)["legacy:1"], { id: "legacy:1", type: "notice", level: "warning", text: refused, created_at: atOf(1) })
    eq([noticeOf(cm, "legacy:2")?.level, byId(cm)["legacy:3"], cm.effects], ["info", undefined, [[], [], []]])
  })

  it("resumed subagents (HE-115), unusual histories, early results, and ApplyPatch edits", () => {
    const start = [
      tool(1, "bg", "Agent", { description: "Away", run_in_background: true }),
      agentStart(2, "k1", "bg", { is_backgrounded: true }),
      tUpd(4, "k1", "completed"),
      tNote(5, "k1", "completed", { summary: "Done" }),
    ]
    eq(call(convert(start), "bg").subagent, { status: "completed", background: true, ended_at: atOf(4), summary: "Done" })
    eq(call(convert([...start, tUpd(6, "k1", "running")]), "bg").subagent, { status: "running", background: true })

    const first = [
      tool(1, "fg", "Agent", { description: "Publish", prompt: "Go" }),
      agentStart(2, "k1", "fg", { description: "Publish", is_backgrounded: false }),
      tUpd(3, "k1", "completed"),
      tNote(4, "k1", "completed", { tool_use_id: "fg" }),
      tres(5, "fg", "Report"),
      tool(6, "sm", "SendMessage", { to: "k1", message: "Again" }),
      agentStart(7, "k1", "sm", { description: "Publish", prompt: "Again", is_backgrounded: true }),
      tres(8, "sm", "Resuming agent k1"),
      sys(9, "task_progress", { task_id: "k1", tool_use_id: "sm", description: "Reading a.md" }),
    ]
    const again = convert(first)
    eq(call(again, "fg").subagent, { status: "running", activity: "Reading a.md" })
    eq([call(again, "sm").kind, call(again, "sm").subagent, again.codes], ["other", undefined, []])
    const done = convert([...first, tUpd(10, "k1", "completed"), tNote(11, "k1", "completed", { tool_use_id: "sm", usage: { tool_uses: 4 } })])
    eq(call(done, "fg").subagent, { status: "completed", activity: "Reading a.md", ended_at: atOf(10), tool_uses: 4 })

    const long = "x".repeat(RESULT_MAX_BYTES + 5)
    const c = noRebuild([
      tres(1, "early", "first"),
      asst(2, [use("early", "Read"), use("open", "Grep", { pattern: "x" })]),
      tres(3, "early", "?"),
      tool(4, "early", "Read"),
      tres(5, "early", long),
      asst(6, [txt("orphan")], "missing"),
      sys(7, "task_updated", { task_id: "never" }),
      sys(8, "hook_response"),
      usr(9, [txt("[Request interrupted by user]")]),
      usr(10, [txt("Who said this?")]),
    ])
    const second = call(c, "legacy:4:0")
    eq([call(c, "early").result?.content, call(c, "open").status, second.result?.truncated], ["first", "running", true])
    is(second.result?.content, truncate(long, RESULT_MAX_BYTES))
    assert.isTrue(second.result?.content.endsWith("\n… [truncated 5 bytes]"))
    const meta4 = c.metas.get("legacy:4:0")
    eq([byId(c)["legacy:6:0"]?.parent_id, noticeOf(c, "legacy:9")?.code, meta4], ["missing", "interrupted", { call_id: "early", session: "s1" }])
    eq(c.codes, ["unmatched_result", "duplicate_call", "unknown_task", "unplaced_text"])

    const earlyWrites = [tres(1, "early", "first"), tool(2, "early", "Read")]
    eq([call(run(earlyWrites), "early").result?.content, call(run(earlyWrites, 1), "early").result], ["first", undefined])

    const patch = {
      changes: [
        { path: "/a.rs", kind: "add", diff: "+x" },
        { path: "/b.rs", kind: "update", move_path: "/c.rs", diff: "@@" },
      ],
    }
    const want = [
      { path: "/a.rs", op: "add", diff: "+x" },
      { path: "/b.rs", op: "update", diff: "@@", move_to: "/c.rs" },
    ]
    eq(call(convert([tool(1, "p", "ApplyPatch", patch)]), "p").changes, want)
  })

  it("reused call ids, subagent compaction, and early Agent result", () => {
    const [deny, allow] = [{ outcome: "deny" }, { outcome: "allow" }] as const
    const r = noRebuild([
      bTool(1, "ls"),
      tres(2, "c", "a"),
      bashPrm("r1", "rm x", deny),
      bTool(4, "rm x", "ag"),
      tres(5, "c", "Denied", "ag", true),
      prm({ id: "r2", tool_name: "Bash", input: {}, tool_use_id: "c" }, allow),
    ])
    eq([statusOf(r, "c", "legacy:4:0"), call(r, "c").result?.content, call(r, "legacy:4:0").result?.content], [["completed", "denied"], "a", "Denied"])
    eq([r.requests[0]?.tool_call_id, r.requests[0]?.parent_id, r.requests[1]?.tool_call_id, r.codes], ["legacy:4:0", "ag", undefined, ["duplicate_call"]])

    const two = convert([
      asst(1, [use("a", "Agent"), use("b", "Agent")]),
      bTool(2, "ls a", "a"),
      bTool(3, "ls b", "b"),
      tres(4, "c", "out a", "a"),
      tres(5, "c", "out b", "b"),
    ])
    const [tc1, tc2] = [call(two, "c"), call(two, "legacy:3:0")]
    eq([tc1.parent_id, tc1.result?.content, tc2.parent_id, tc2.result?.content], ["a", "out a", "b", "out b"])

    const amb = convert([bTool(1, "one"), bTool(2, "two"), tres(3, "c", "which?")])
    eq([statusOf(amb, "c", "legacy:2:0"), amb.made[2], amb.codes], [["running", "running"], [], ["duplicate_call", "ambiguous_call"]])
    assert.isTrue(amb.items.every((i) => i.type !== "tool_call" || i.result === undefined))

    const diff = noRebuild([bash(1, "s1", "ls"), bashPrm("r", "rm x", deny), bash(3, "s2", "rm x"), bashDenied(4, "s2")])
    eq([diff.requests[0]?.tool_call_id, ...statusOf(diff, "legacy:3:0", "c")], ["legacy:3:0", "denied", "running"])
    const same = convert([bash(1, "s1", "rm x"), bashPrm("r", "rm x", deny), bash(3, "s2", "rm x"), bashDenied(4, "s2")])
    eq([same.requests[0]?.tool_call_id, ...statusOf(same, "legacy:3:0", "c")], ["c", "failed", "running"])

    const byIn = noRebuild([
      asst(1, [use("a", "Agent"), use("b", "Agent")]),
      bTool(3, "ls a", "a"),
      bashPrm("r", "ls b", deny),
      bTool(5, "ls b", "b"),
      tres(6, "c", "out a", "a"),
      tres(7, "c", "Denied", "b", true),
      bashPrm("r2", "ls c", allow),
    ])
    eq([byIn.requests[0]?.tool_call_id, byIn.requests[0]?.parent_id, byIn.requests[1]?.tool_call_id], ["legacy:5:0", "b", undefined])
    eq([statusOf(byIn, "c", "legacy:5:0"), byIn.codes], [["completed", "denied"], ["duplicate_call"]])

    const none = noRebuild([
      bash(1, "s1", "ls a"),
      msg(2, { type: "user", session_id: "s1", message: { content: [res("c", "a")] } }),
      bashPrm("r", "rm c", deny),
      bash(4, "s2", "ls b"),
      bashDenied(5, "s2"),
    ])
    const gotNone = [none.requests[0]?.tool_call_id, ...statusOf(none, "c", "legacy:4:0"), none.codes, none.state.session]
    eq(gotNone, [undefined, "completed", "failed", ["duplicate_call"], "s2"])

    const inOrder = convert([tool(1, "ag", "Agent"), cb(2, "ag"), asst(3, [txt("Meanwhile")]), synth(4, "Child summary", "ag"), tres(5, "ag", "done")])
    eq([compOf(inOrder, "legacy:2")?.parent_id, compOf(inOrder, "legacy:2")?.summary, inOrder.codes], ["ag", "Child summary", []])
    const before = noRebuild([cb(1), cb(2, "ag"), synth(3, "Child summary", "ag"), tool(4, "ag", "Agent"), tres(5, "ag", "done")])
    const [b1, b2] = [compOf(before, "legacy:1"), compOf(before, "legacy:2")]
    eq([b2?.parent_id, b2?.summary, b1?.summary, before.codes], ["ag", "Child summary", undefined, []])

    const agent = tool(2, "ag", "Agent", { description: "Away" })
    const meta = { agentId: "x", resolvedModel: "haiku", agentType: "Explore", totalToolUseCount: 3, isAsync: true, status: "async_launched" }
    const launched = (id: number) => msg(id, { type: "user", message: { content: [res("ag", "Launched")] }, tool_use_result: meta })
    const [early, ordered] = [call(noRebuild([launched(1), agent]), "ag"), call(convert([agent, launched(3)]), "ag")]
    eq(early.subagent, { status: "running", background: true, model: "haiku", agent_type: "Explore", tool_uses: 3 })
    eq([early.status, early.subagent], [ordered.status, ordered.subagent])
  })

  it("turn result text, mid-turn rebuilds, API errors, slim tool results, and line effects", () => {
    const c = convert([
      userMsg(1, "Go"),
      asst(2, [txt("Done.")]),
      result(3, { subtype: "success", result: "Done.", num_turns: 1 }),
      result(4, { subtype: "success", result: "The report is in.", num_turns: 1 }),
      result(5, { subtype: "error_during_execution", is_error: true, result: "Boom" }),
      tool(6, "a1", "Agent", { description: "d" }),
      agentStart(7, "t1", "a1", { session_id: "s1", description: "Look", prompt: "Look at it" }),
      userMsg(8, "Start working on this task."),
    ])
    const items = byId(c)
    const ids = c.items.map((i) => i.id)
    eq(ids, ["legacy:1", "legacy:2:0", "legacy:3", "legacy:4:result", "legacy:4", "legacy:5", "a1", "legacy:8"])
    const r4 = { id: "legacy:4:result", type: "assistant_message", text: "The report is in.", created_at: atOf(4), metadata: { from_result: true } }
    eq(items["legacy:4:result"], r4)
    const failed = items["legacy:5"]
    eq([failed?.type === "turn_result" ? failed.error : undefined, call(c, "a1").metadata], ["Boom", { description: "Look", prompt: "Look at it" }])
    const metas = Object.fromEntries(c.metas)
    const mGot = [metas["legacy:3"], metas["legacy:4:result"], metas["legacy:4"], metas["legacy:5"], metas["a1"], Object.keys(metas).length]
    const mWant = [
      { result_text: "Done." },
      { from_result: true },
      { result_text: "The report is in." },
      { result_text: "Boom" },
      { session: "s1", subagent_task: "t1" },
      5,
    ]
    eq(mGot, mWant)

    const mid = convert([
      userMsg(1, "Go"),
      asst(2, [txt("One"), use("x", "Read"), txt("Two")]),
      tres(3, "x", ""),
      result(4, { subtype: "success", result: "One\nTwo", num_turns: 1 }),
    ])
    assert.isUndefined(byId(mid)["legacy:4:result"])

    const rlInfo = { rate_limit_info: { status: "rejected", resetsAt: 1 } }
    const apiErr = { is_api_error_message: true, error: "rate_limit", api_error: "usage_limit_reached", api_error_params: rlInfo }
    const api = convert([
      msg(1, { type: "assistant", parent_tool_use_id: null, session_id: "s1", uuid: "u1", message: { content: [txt("You've hit your limit")] }, ...apiErr }),
    ])
    eq(api.items, [{ id: "legacy:1", type: "notice", level: "error", text: "You've hit your limit", code: "usage_limit_reached", created_at: atOf(1) }])
    eq(api.effects[0], [
      { _tag: "RateLimit", info: rlInfo },
      { _tag: "TurnStarted", from: "assistant" },
      { _tag: "AgentAt", uuid: "u1" },
    ])

    const big = "y".repeat(RESULT_MAX_BYTES + 1)
    const slimRes = [res("r", [{ type: "image", source: {} }, txt("a picture")]), res("b", [txt(big)])]
    const slim = convert([
      asst(1, [use("r", "Read", { file_path: "/p.png" }), use("b", "Bash", { command: "cat" })]),
      msg(2, { type: "user", message: { content: slimRes }, tool_use_result: { status: "failed" } }),
    ])
    eq(call(slim, "r").result, { content: "[image]\na picture" })
    eq([call(slim, "b").result, call(slim, "b").status], [{ content: truncate(big, RESULT_MAX_BYTES), truncated: true }, "completed"])

    const s1 = { _tag: "SessionStarted", sessionId: "s1", codeMode: false }
    const s2 = { _tag: "SessionStarted", sessionId: "s2", codeMode: true }
    eq(effectsOf({ type: "system", subtype: "init", session_id: "s1", tools: ["Bash"] }), [s1, { _tag: "TurnStarted", from: "init" }])
    eq(effectsOf({ type: "system", subtype: "init", session_id: "s2", tools: ["REPL", "Poll", "Bash"] })?.[0], s2)
    const noteText = "<task-notification><task-id> b1 </task-id></task-notification>"
    const echo = {
      type: "user",
      isReplay: true,
      uuid: "u9",
      parent_tool_use_id: null,
      origin: { kind: "task-notification" },
      message: { content: [txt(noteText)] },
    }
    eq([effectsOf(echo), run([msg(1, echo)]).items], [[{ _tag: "Echoed", uuid: "u9", taskNotification: "b1" }], []])
    eq(effectsOf({ type: "user", isReplay: true, uuid: "u8", message: { content: "Go on" } }), [{ _tag: "Echoed", uuid: "u8", taskNotification: null }])
    eq(effectsOf({ type: "rate_limit_event", rate_limit_info: { status: "allowed" } }), [{ _tag: "RateLimit", info: { status: "allowed" } }])
    const hit = { type: "result", subtype: "success", is_error: true, result: "You've hit your limit", api_error: "usage_limit_reached" }
    eq(effectsOf(hit), [{ _tag: "TurnEnded", error: "You've hit your limit", interrupted: false, usageLimit: true }])
    eq(effectsOf({ type: "result", subtype: "success", result: "ok" }), [{ _tag: "TurnEnded", error: null, interrupted: false, usageLimit: false }])

    const st = run([
      msg(1, stream({ type: "message_start", message: {} })),
      msg(2, stream({ type: "content_block_start", index: 0, content_block: { type: "text", text: "" } })),
      msg(3, stream({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "Hel" } })),
      msg(4, stream({ type: "content_block_delta", index: 0, delta: { type: "input_json_delta", partial_json: "{" } })),
      msg(5, stream({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "lo" } }, "ag")),
      msg(6, stream({ type: "message_stop" })),
    ])
    const startEf = [{ _tag: "TurnStarted", from: "message_start" }, { _tag: "PreviewReset" }]
    eq([st.effects, st.items], [[startEf, [{ _tag: "PreviewReset" }], [{ _tag: "PreviewText", text: "Hel" }], [], [], []], []])

    const errCases: ReadonlyArray<readonly [Readonly<Record<string, unknown>>, string | null]> = [
      [{ subtype: "success", result: "fine" }, null],
      [{ subtype: "success", is_error: true, result: "Nope" }, "Nope"],
      [{ subtype: "error_during_execution", errors: ["a", 1, "b"] }, "a\nb"],
      [{ subtype: "error_max_turns" }, 'run ended with "error_max_turns"'],
    ]
    for (const [fields, wantErr] of errCases) is(resultError(resultLine(fields)), wantErr)
    const leftover = resultLine({ subtype: "success", num_turns: 0, origin: { kind: "task-notification" } })
    const own = resultLine({ subtype: "success", num_turns: 1, origin: { kind: "task-notification" } })
    const other = resultLine({ subtype: "success", num_turns: 1, user_message_uuids: ["x"] })
    const plain = resultLine({ subtype: "success", num_turns: 1 })
    const foreignCases = [
      [leftover, { sawResult: false, awaiting: false }, true],
      [leftover, { sawResult: true, awaiting: false }, false],
      [own, { sawResult: true, awaiting: true }, true],
      [other, { sawResult: true, awaiting: true }, true],
      [plain, { sawResult: false, awaiting: true }, false],
      [own, { sawResult: true, awaiting: false }, false],
    ] as const
    for (const [line, ctx, wantForeign] of foreignCases) is(isForeignResult(line, ctx), wantForeign)
  })
})
