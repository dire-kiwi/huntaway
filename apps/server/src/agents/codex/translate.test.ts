import { assert, describe, it } from "@effect/vitest"
import { applyEvents, initialState, type Item, type NewEvent, type SavedEvent, type Snapshot, TaskId, Timestamp } from "@huntaway/contracts"
import { HashMap, Result } from "effect"
import { requestForPrompt } from "../claude/requests.ts"
import { stateFromItems as claudeState } from "../claude/state.ts"
import { type CodexLine, decodeValue } from "./lines.ts"
import { type CodexEffect, type CodexState, emptyState, numbered, observe, stateFromItems, translate } from "./translate.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)
const thread = TaskId.make("thread")
const at = Timestamp.make("2026-11-06T00:00:00.000Z")

const makeHarness = () => {
  let state: CodexState = emptyState
  let snapshot: Snapshot = initialState({ id: thread, harness: "codex", status: "running", created_at: at })
  let session: string | null = null
  let writeNo = 0
  const effects: Array<CodexEffect> = []
  const append = (events: ReadonlyArray<NewEvent>) => {
    for (const e of events) snapshot = applyEvents(snapshot, [{ ...e, thread_id: thread, seq: snapshot.seq + 1 } satisfies SavedEvent])
  }
  const board = (events: ReadonlyArray<NewEvent>) => {
    append(events)
    state = observe(state, events)
  }
  const line = (v: unknown) => {
    const d = decodeValue(v)
    if (Result.isFailure(d)) assert.fail(`not a line: ${d.failure._tag}`)
    const t = translate(state, d.success, { session, compact: false, at, writeNo: numbered(d.success) ? ++writeNo : 0, stopping: false, sawResult: false })
    state = t.state
    append(t.events)
    effects.push(...t.effects)
    for (const e of t.effects) if (e._tag === "SessionStarted") session = e.sessionId
  }
  const started = (t: Readonly<Record<string, unknown>>) => line({ method: "thread/started", params: { thread: t } })
  const event = (method: string, threadId: string, extra: Readonly<Record<string, unknown>>) => line({ method, params: { ...extra, threadId } })
  started({ id: "main" })
  return {
    items: () => snapshot.items,
    requests: () => snapshot.requests,
    session: () => session,
    writeNo: () => writeNo,
    setState: (s: CodexState) => {
      state = s
    },
    effects,
    line,
    started,
    event,
    item: (threadId: string, item: Readonly<Record<string, unknown>>) => {
      event("item/started", threadId, { item })
      event("item/completed", threadId, { item })
    },
    user: (text: string) => board([{ type: "item.added", item: { id: `legacy:${++writeNo}`, type: "user_message", text, created_at: at } }]),
    ask: (id: string, tool: string, input: unknown, status: "pending" | "allowed" | "denied") => {
      const req =
        requestForPrompt(
          claudeState(snapshot.items, snapshot.requests, () => undefined),
          { id: `r-${id}`, tool_name: tool, input, tool_use_id: id, created_at: at },
        ).request ?? assert.fail("no request")
      board([{ type: "request.opened", request: req }])
      if (status !== "pending") board([{ type: "request.resolved", request_id: `r-${id}`, resolution: { outcome: status === "allowed" ? "allow" : "deny" } }])
    },
  }
}

type Harness = ReturnType<typeof makeHarness>
const lineOf = (v: unknown): CodexLine => {
  const d = decodeValue(v)
  return Result.isSuccess(d) ? d.success : assert.fail(`not a line: ${d.failure._tag}`)
}
const run = (feed: (h: Harness) => void): Harness => {
  const h = makeHarness()
  feed(h)
  return h
}
const byId = (items: ReadonlyArray<Item>): Readonly<Record<string, Item>> => Object.fromEntries(items.map((i) => [i.id, i]))
const callOf = (items: Readonly<Record<string, Item>>, id: string) => {
  const found = items[id]
  return found?.type === "tool_call" ? found : assert.fail(`${id} is not a call`)
}
const cmd = (id: string, command: string, extra: Readonly<Record<string, unknown>> = {}) => ({ type: "commandExecution", id, command, ...extra })
const collabCall = (id: string, tool: string, status: string, extra: Readonly<Record<string, unknown>> = {}) => ({
  type: "collabAgentToolCall",
  id,
  tool,
  status: "completed",
  senderThreadId: "main",
  receiverThreadIds: ["child"],
  prompt: "Inspect config",
  model: "gpt-6.1-sol",
  agentsStates: { child: { status, ...extra } },
})
const subAct = (id: string, kind: string, agentThreadId: string, extra: Readonly<Record<string, unknown>> = {}) => ({
  type: "subAgentActivity",
  id,
  kind,
  agentThreadId,
  ...extra,
})

const restarted = (f: Harness, restart: () => void) => {
  f.user("Go")
  f.event("item/started", "main", { item: cmd("sh", "make", { cwd: "/w" }) })
  restart()
  f.event("item/started", "main", { item: cmd("sh", "make", { cwd: "/w" }) })
  f.ask("sh", "Bash", { command: "make", cwd: "/w" }, "allowed")
  f.event("item/completed", "main", { item: cmd("sh", "make", { status: "completed", aggregatedOutput: "ok", exitCode: 0 }) })
  f.item("main", { type: "agentMessage", id: "m", text: "Built." })
  f.event("item/completed", "main", { item: { type: "agentMessage", id: "m", text: "Built." } })
  f.event("turn/completed", "main", { turn: { id: "t1", status: "completed" } })
}

describe("the Codex translator", () => {
  it("each kind of item, plans, and approvals", () => {
    const h = run((f) => {
      f.user("Go")
      f.item("main", { type: "reasoning", id: "r", summary: ["Thinking it over"] })
      f.item("main", cmd("sh", "/usr/bin/bash -lc 'ls'", { cwd: "/w", status: "completed", aggregatedOutput: "a\n", exitCode: 0 }))
      f.item("main", cmd("bad", "false", { status: "failed", aggregatedOutput: "", exitCode: 1 }))
      const changes = [
        { path: "/w/a.rs", kind: { type: "add" }, diff: "+x" },
        { path: "/w/b.rs", kind: { type: "update", move_path: "/w/c.rs" }, diff: "@@" },
      ]
      f.item("main", { type: "fileChange", id: "fc", status: "completed", changes })
      f.item("main", {
        type: "mcpToolCall",
        id: "mcp",
        server: "gh",
        tool: "pr_view",
        arguments: { pr: 1 },
        status: "completed",
        result: { content: [{ type: "text", text: "PR" }] },
      })
      f.item("main", {
        type: "dynamicToolCall",
        id: "dyn",
        tool: "lookup",
        arguments: {},
        status: "completed",
        contentItems: [{ type: "inputText", text: "found" }],
      })
      f.item("main", {
        type: "dynamicToolCall",
        id: "board",
        namespace: "huntaway",
        tool: "get_task",
        arguments: { task_id: "X-1" },
        status: "completed",
        contentItems: [],
      })
      f.item("main", { type: "webSearch", id: "web", query: "huntaway", results: [1, 2] })
      f.item("main", { type: "webSearch", id: "fetch", action: { url: "https://example.com" } })
      f.item("main", { type: "imageView", id: "img", path: "/w/a.png" })
      f.event("error", "main", { willRetry: true, error: { message: "overloaded" } })
      f.event("warning", "main", { message: "slow" })
      f.item("main", { type: "agentMessage", id: "msg", text: "Done." })
      f.item("main", { type: "contextCompaction", id: "squash" })
      f.event("turn/completed", "main", { turn: { id: "t1", status: "completed", durationMs: 1500 } })
    })
    const items = byId(h.items())
    const [sh, bad, board, dyn, mcp, web, fetchC, img] = ["sh", "bad", "board", "dyn", "mcp", "web", "fetch", "img"].map((k) => callOf(items, k))
    eq(
      [sh?.result, bad?.result],
      [
        { content: "a\n", exit_code: 0 },
        { content: "(exit code 1)", exit_code: 1 },
      ],
    )
    eq([sh?.name, sh?.command, img?.name, img?.path], ["Bash", "ls", "Read", "/w/a.png"])
    eq(callOf(items, "fc").changes, [
      { path: "/w/a.rs", op: "add", diff: "+x" },
      { path: "/w/b.rs", op: "update", diff: "@@", move_to: "/w/c.rs" },
    ])
    eq([board?.name, board?.kind, board?.server, dyn?.name, dyn?.kind, dyn?.result?.content], ["get_task", "mcp", "huntaway", "lookup", "other", "found"])
    eq([mcp?.server, mcp?.result?.content, web?.query, web?.result?.content, fetchC?.url], ["gh", "PR", "huntaway", "2 results", "https://example.com"])
    eq([items["msg"]?.type, items["r"]?.type, items["squash"]?.type], ["assistant_message", "reasoning", "compaction"])
    const meta = { subtype: "success", num_turns: 1, total_cost_usd: 0 }
    eq(h.items().at(-1), { id: `legacy:${h.writeNo()}`, type: "turn_result", ok: true, created_at: at, duration_ms: 1500, metadata: meta })
    eq(
      h.effects.flatMap((e) => (e._tag === "Notice" ? [e.text] : [])),
      ["Codex: overloaded (retrying)", "Codex: slow"],
    )
    const ends = h.effects.filter((e) => e._tag === "Compacted" || e._tag === "TurnEnded")
    eq(ends, [
      { _tag: "Compacted", trigger: "auto" },
      { _tag: "TurnEnded", error: null, interrupted: false, usageLimit: false },
    ])

    const p = run((f) => {
      f.event("turn/plan/updated", "main", {
        turnId: "t1",
        plan: [
          { step: "Read", status: "inProgress" },
          { step: "Write", status: "pending" },
        ],
      })
      f.event("turn/plan/updated", "main", {
        turnId: "t1",
        plan: [
          { step: "Read", status: "completed" },
          { step: "Write", status: "inProgress" },
        ],
      })
    })
    const plans = p.items().flatMap((i) => (i.type === "tool_call" && i.kind === "todo" ? [[i.id, i.status, i.todos]] : []))
    eq(plans, [
      [
        "plan-main-t1",
        "completed",
        [
          { text: "Read", status: "completed" },
          { text: "Write", status: "in_progress" },
        ],
      ],
    ])

    const ap = run((f) => {
      f.event("item/started", "main", { item: cmd("rm", "rm -rf x", { cwd: "/w" }) })
      f.ask("rm", "Bash", { command: "rm -rf x", cwd: "/w", description: "Clean up" }, "denied")
      f.event("item/completed", "main", { item: cmd("rm", "rm -rf x", { status: "declined" }) })
      const change = { type: "fileChange", id: "fc", changes: [{ path: "/w/a", kind: { type: "add" }, diff: "+" }] }
      f.event("item/started", "main", { item: change })
      f.ask("fc", "ApplyPatch", { changes: [{ path: "/w/a", kind: "add", move_path: null, diff: "+" }], reason: "Needed" }, "allowed")
      f.event("item/completed", "main", { item: { ...change, status: "completed" } })
      f.item("main", cmd("auto", "curl x", { status: "declined" }))
    })
    const r = Object.fromEntries(ap.requests().map((x) => [x.id, x]))
    const [rm, fc, apItems] = [r["r-rm"], r["r-fc"], byId(ap.items())]
    eq([rm?.tool_call_id, rm?.type === "permission" ? rm.kind : null, rm?.resolution?.outcome], ["rm", "shell", "deny"])
    eq([fc?.tool_call_id, fc?.type === "permission" ? fc.title : null, ap.requests().map((x) => x.resolution?.outcome)], ["fc", "/w/a", ["deny", "allow"]])
    eq([callOf(apItems, "rm").status, callOf(apItems, "fc").status, callOf(apItems, "auto").status], ["denied", "completed", "denied"])
  })

  it("subagents, collab actions, hosted activity, failures, and prompts", () => {
    const h = run((f) => {
      f.started({ id: "child", parentThreadId: "main", preview: "Inspect config", agentRole: "explorer" })
      f.started({ id: "nested", source: { subAgent: { thread_spawn: { parent_thread_id: "child" } } }, preview: "Check env" })
      f.item("main", collabCall("spawn", "spawnAgent", "running"))
      f.event("turn/started", "child", { turn: { id: "child-turn" } })
      f.event("item/agentMessage/delta", "child", { delta: "Config" })
      f.item("child", { type: "agentMessage", id: "text", text: "Config report" })
      f.item("child", cmd("bash", "ls", { status: "completed", aggregatedOutput: "config.rs" }))
      f.item("nested", { type: "reasoning", id: "think", summary: ["Check environment"] })
      f.event("turn/completed", "child", { turn: { id: "child-turn", status: "completed" } })
    })
    const items = byId(h.items())
    const child = callOf(items, "codex-agent-child")
    const { ended_at, ...s } = child.subagent ?? assert.fail("no subagent")
    eq([child.name, child.kind, child.title, child.status, ended_at], ["Agent", "subagent", "Inspect config", "completed", at])
    eq(s, { status: "completed", background: true, agent_type: "explorer", model: "gpt-6.1-sol" })
    const parents = ["codex-agent-nested", "bash", "text", "think"].map((k) => items[k]?.parent_id)
    eq(parents, ["codex-agent-child", "codex-agent-child", "codex-agent-child", "codex-agent-nested"])
    const mainEf = h.effects.filter((e) => ["TurnStarted", "TurnEnded", "PreviewText", "SessionStarted"].includes(e._tag))
    eq(
      [mainEf, h.effects.filter((e) => e._tag === "SubagentEnded")],
      [[{ _tag: "SessionStarted", sessionId: "main" }], [{ _tag: "SubagentEnded", id: "codex-agent-child", status: "completed", summary: null }]],
    )

    const collab = run((f) => {
      const steps: ReadonlyArray<readonly [string, string]> = [
        ["spawnAgent", "running"],
        ["wait", "completed"],
        ["followupTask", "running"],
        ["sendMessage", "running"],
        ["wait", "errored"],
        ["resumeAgent", "running"],
        ["closeAgent", "shutdown"],
      ]
      steps.forEach(([tool, status], i) => f.item("main", collabCall(`call${i + 1}`, tool, status, { message: "Child report" })))
    })
    const { ended_at: _e, ...cs } = callOf(byId(collab.items()), "codex-agent-child").subagent ?? assert.fail("no subagent")
    eq(cs, { status: "stopped", background: true, model: "gpt-6.1-sol", summary: "Child report" })

    const hosted = run((f) => {
      f.item("main", subAct("hosted1", "started", "hosted", { model: "gpt-6.1-sol" }))
      f.started({ id: "hosted", parentThreadId: "main", preview: "Find tests" })
      f.item("hosted", subAct("hosted2", "started", "nested"))
      f.item("main", subAct("hosted3", "completed", "hosted"))
      f.item("hosted", subAct("hosted4", "interrupted", "nested"))
    })
    const hs = byId(hosted.items())
    const [hHosted, hNested] = [callOf(hs, "codex-agent-hosted"), callOf(hs, "codex-agent-nested")]
    eq([hHosted.subagent?.status, hHosted.metadata], ["completed", { description: "Find tests", prompt: "Find tests" }])
    eq([hNested.subagent?.status, hs["codex-agent-nested"]?.parent_id], ["stopped", "codex-agent-hosted"])

    const failed = run((f) => {
      f.item("main", {
        type: "collabAgentToolCall",
        id: "bad-spawn",
        tool: "spawnAgent",
        status: "failed",
        receiverThreadIds: [],
        agentsStates: { missing: { status: "notFound" } },
      })
      f.started({ id: "review", source: { subAgent: "review" } })
      f.event("turn/completed", "child", { turn: { id: "child-turn", status: "failed", error: { message: "Child failed" } } })
      f.event("turn/completed", "main", { turn: { id: "main-turn", status: "completed" } })
    })
    const fRows = failed
      .items()
      .map((i) => [i.type, i.type === "tool_call" ? i.name : undefined, i.type === "tool_call" ? i.status : i.type === "turn_result" ? i.ok : undefined])
    eq(
      [fRows, failed.session()],
      [
        [
          ["tool_call", "spawnAgent", "failed"],
          ["turn_result", undefined, true],
        ],
        "main",
      ],
    )

    const pr = run((f) => {
      f.started({ id: "child", parentThreadId: "main", preview: "Look" })
      f.event("item/started", "child", { item: cmd("c1", "ls", { cwd: "/w" }) })
      f.ask("c1", "Bash", { command: "ls", cwd: "/w" }, "pending")
      f.event("turn/completed", "child", { turn: { id: "ct", status: "failed", error: { message: "It broke" } } })
    })
    eq([pr.requests()[0]?.tool_call_id, pr.requests()[0]?.parent_id], ["c1", "codex-agent-child"])
    eq(
      pr.effects.filter((e) => e._tag === "SubagentEnded"),
      [{ _tag: "SubagentEnded", id: "codex-agent-child", status: "failed", summary: "It broke" }],
    )
  })

  it("truncation, store restarts, purity, interruption, usage limit, compaction, and side effects", () => {
    const bigItems = run((f) =>
      f.item("main", cmd("big", "cat big", { status: "completed", aggregatedOutput: `${"x".repeat(40_000)}\n`, exitCode: 0 })),
    ).items()
    const big = callOf(byId(bigItems), "big")
    eq([big.result?.truncated, big.result?.exit_code], [true, 0])
    assert.match(big.result?.content ?? "", /\n… \[truncated \d+ bytes\]$/)

    const a = run((f) => restarted(f, () => {}))
    const b = run((f) => restarted(f, () => f.setState(stateFromItems(f.items()))))
    eq(
      [b.items(), b.items().map((i) => i.type), b.requests()[0]?.tool_call_id],
      [a.items(), ["user_message", "tool_call", "assistant_message", "turn_result"], "sh"],
    )

    const ctx = { session: "main", compact: false, at, writeNo: 7, stopping: false, sawResult: false }
    const started = translate(emptyState, lineOf({ method: "item/started", params: { threadId: "main", item: cmd("sh", "ls", { cwd: "/w" }) } }), ctx)
    eq([started.events.map((e) => e.type), started.effects], [["item.added"], [{ _tag: "Working" }]])
    eq(translate(started.state, lineOf({ method: "item/started", params: { threadId: "main", item: cmd("sh", "ls") } }), ctx).events, [])
    const intrLine = lineOf({ method: "turn/completed", params: { threadId: "main", turn: { id: "t", status: "interrupted" } } })
    const ended = translate(started.state, intrLine, { ...ctx, stopping: true })
    const intrMeta = { subtype: "error_during_execution", num_turns: 1, total_cost_usd: 0 }
    const intrItem = {
      id: "legacy:7",
      type: "turn_result",
      ok: false,
      created_at: at,
      interrupted: true,
      error: "The turn was interrupted",
      metadata: intrMeta,
    }
    eq(ended.events, [
      { type: "item.updated", item_id: "sh", patch: { status: "cancelled" } },
      { type: "item.added", item: intrItem },
    ])
    eq([...ended.metas], [["legacy:7", { result_text: "The turn was interrupted" }]])
    eq(ended.effects, [{ _tag: "TurnEnded", error: "The turn was interrupted", interrupted: true, usageLimit: false }])
    is(HashMap.size(started.state.calls), 1)
    const kidLine = lineOf({ method: "item/completed", params: { threadId: "kid", item: { type: "agentMessage", id: "m", text: "hi" } } })
    const child = translate(emptyState, kidLine, ctx).events[0]
    is(child?.type === "item.added" ? child.item.parent_id : null, "codex-agent-kid")

    const c1 = { ...ctx, writeNo: 1 }
    const limErr = { message: "You've hit your usage limit", codexErrorInfo: "usageLimitExceeded" }
    const limited = lineOf({ method: "turn/completed", params: { threadId: "main", turn: { id: "t", status: "failed", error: limErr } } })
    eq(translate(emptyState, limited, c1).effects, [{ _tag: "TurnEnded", error: "You've hit your usage limit", interrupted: false, usageLimit: true }])
    const compacted = lineOf({ method: "thread/compacted", params: { threadId: "main" } })
    const first = translate(emptyState, compacted, { ...c1, compact: true })
    eq([first.effects, [...first.metas]], [[{ _tag: "TurnEnded", error: null, interrupted: false, usageLimit: false }], [["legacy:1", { compact: true }]]])
    eq([translate(emptyState, compacted, { ...c1, compact: true, sawResult: true }).events, translate(emptyState, compacted, c1).effects], [[], []])

    const ef = run((f) => {
      f.event("turn/started", "main", { turn: { id: "t1" } })
      f.event("item/started", "main", { item: { type: "agentMessage", id: "m" } })
      f.event("item/agentMessage/delta", "main", { delta: "Hel" })
      f.event("item/started", "main", { item: { type: "dynamicToolCall", id: "w", namespace: "huntaway", tool: "wait", arguments: {} } })
      f.event("item/started", "main", { item: { type: "mcpToolCall", id: "x", server: "gh", tool: "pr_view", arguments: {} } })
      f.event("account/rateLimits/updated", "main", { rateLimits: { primary: { usedPercent: 1 } } })
      f.event("thread/tokenUsage/updated", "main", { tokenUsage: { total: {} } })
      f.event("mcpServer/startupStatus/updated", "main", { name: "gh", status: "failed", error: "no gh" })
      f.line({ method: "huntaway/boardTools", params: { dynamic: false } })
      f.line({ type: "user", isReplay: true, uuid: "u1", message: { role: "user", content: "more" } })
    })
    eq(ef.effects.slice(1), [
      { _tag: "TurnStarted", turnId: "t1" },
      { _tag: "PreviewReset" },
      { _tag: "PreviewReset" },
      { _tag: "PreviewText", text: "Hel" },
      { _tag: "Working" },
      { _tag: "RateLimits", rateLimits: { primary: { usedPercent: 1 } } },
      { _tag: "TokenUsage", params: { tokenUsage: { total: {} }, threadId: "main" } },
      { _tag: "Notice", text: "MCP server gh failed to start", detail: "no gh" },
      { _tag: "BoardToolsRefused" },
      { _tag: "Echoed", uuid: "u1" },
    ])
  })
})
