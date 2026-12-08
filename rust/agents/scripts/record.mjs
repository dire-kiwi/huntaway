#!/usr/bin/env node
// Records what the TypeScript Claude driver (apps/server/src/agents/claude) makes, as the golden fixtures
// rust/agents/tests/ hold huntaway-agents to, byte for byte (HE-141, R3.2). Run it again when the TypeScript driver,
// its tests' cases or the recorded sessions change:
//
//   node rust/agents/scripts/record.mjs
//
// It imports the TypeScript modules directly (node strips their types) and writes rust/agents/tests/fixtures/:
//
//   launch.json        every case of launch.test.ts (the 13 recorded `launchGoldens`, with that test's overrides, and
//                      its other scenarios, and a few more): the `ClaudeLaunchInput` and what `claudeLaunch` gave
//   lines.json         every line Claude Code wrote in the 22 recorded sessions, and lines.test.ts's own: what
//                      `decodeLine` made of it (the line as decoded, or why it was skipped)
//   sessions/<n>.json  each recorded Claude session (packages/testing/fixtures/threads/claude), replayed as
//                      fixtures.test.ts's `replay` does: each step, what it made (events, metas, effects, warnings),
//                      and the thread it left
//   translate.json     translate.test.ts's histories, each write and what it made, and its tables of what a line tells
//                      the run (`resultError`, `isForeignResult`, `turnCost`)
//
// Events, items and requests are written as the contract's schemas encode them (the wire's order of keys); what the
// schemas leave as unknown (a patch's values, metadata, a tool's input) keeps the order the TypeScript gave it.
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"

const here = dirname(fileURLToPath(import.meta.url))
const root = join(here, "../../..")
const out = join(here, "../tests/fixtures")
const ts = (p) => import(pathToFileURL(join(root, p)).href)

const { Schema, Option, Predicate } = await ts("packages/contracts/node_modules/effect/dist/index.js")
const C = await ts("packages/contracts/src/index.ts")
const { decodeLine } = await ts("apps/server/src/agents/claude/lines.ts")
const { ASK_USER, EXIT_PLAN, requestForPrompt } = await ts("apps/server/src/agents/claude/requests.ts")
const T = await ts("apps/server/src/agents/claude/translate.ts")
const { jsonText, RESULT_MAX_BYTES } = await ts("apps/server/src/agents/claude/tools.ts")
const { ItemMeta } = await ts("apps/server/src/threads/model.ts")
const { claudeLaunch } = await ts("apps/server/src/agents/claude/launch.ts")
const { noRunTools } = await ts("apps/server/src/agents/claude/access.ts")
const { defaultRuleSet } = await ts("apps/server/src/agents/rules.ts")
const { launchGoldens } = await ts("apps/server/src/agents/claude/fixtures/launchSpecs.ts")
const { Effect } = await ts("packages/contracts/node_modules/effect/dist/index.js")

const write = (file, value) => {
  mkdirSync(dirname(file), { recursive: true })
  writeFileSync(file, `${JSON.stringify(value, null, 1)}\n`)
}

// ---- encoding as the wire does ----------------------------------------------------------------------------------

const encodeSaved = Schema.encodeUnknownSync(C.SavedEvent)
const encodeItem = Schema.encodeUnknownSync(C.Item)
const encodeRequest = Schema.encodeUnknownSync(C.ThreadRequest)
const encodeMeta = Schema.encodeUnknownSync(ItemMeta)

/** A NewEvent as the contract encodes it, without the thread and seq it is saved with. */
const newEvent = (e) => {
  const { thread_id: _t, seq: _s, ...rest } = encodeSaved({ ...e, thread_id: "thread", seq: 1 })
  return rest
}
const metasOf = (metas) => [...metas].map(([id, meta]) => [id, encodeMeta(meta)])
const thread = C.TaskId.make("thread")
const at = C.Timestamp.make("2026-11-01T00:00:00.000Z")

// ---- the recorded sessions (fixtures.test.ts) --------------------------------------------------------------------

const Entry = Schema.Struct({
  dir: Schema.String,
  run: Schema.optionalKey(Schema.Finite),
  msg: Schema.optionalKey(Schema.Unknown),
  line: Schema.optionalKey(Schema.String),
})
const InUser = Schema.Struct({
  type: Schema.Literal("user"),
  message: Schema.Struct({ content: Schema.Array(Schema.Struct({ text: Schema.optionalKey(Schema.String) })) }),
})
const InControl = Schema.Struct({ type: Schema.Literal("control_request"), request: Schema.Struct({ subtype: Schema.String }) })
const InAnswer = Schema.Struct({
  type: Schema.Literal("control_response"),
  response: Schema.Struct({
    request_id: Schema.String,
    response: Schema.optionalKey(
      Schema.Struct({
        behavior: Schema.String,
        message: Schema.optionalKey(Schema.String),
        updatedInput: Schema.optionalKey(Schema.Unknown),
        updatedPermissions: Schema.optionalKey(Schema.Array(Schema.Unknown)),
      }),
    ),
  }),
})
const option = (schema) => (input) => Option.getOrNull(Schema.decodeUnknownOption(schema)(input))
const entryOf = option(Entry)
const inUser = option(InUser)
const inControl = option(InControl)
const inAnswer = option(InAnswer)
const isMode = Schema.is(C.PermissionMode)

const sessionsDir = join(root, "packages/testing/fixtures/threads/claude")
const scenarios = readdirSync(sessionsDir)
  .toSorted()
  .map((name) => {
    const dir = join(sessionsDir, name)
    const lines = (file) =>
      readFileSync(join(dir, file), "utf8")
        .split("\n")
        .filter((l) => l.trim() !== "")
        .map((l) => JSON.parse(l))
    return { name, fixture: JSON.parse(readFileSync(join(dir, "fixture.json"), "utf8")), session: lines("session.jsonl") }
  })

/** A session's steps as fixtures.test.ts's `stepsOf` makes them, a line's raw text kept. */
const stepsOf = (data) =>
  data.session.flatMap((raw) => {
    const entry = entryOf(raw)
    if (entry === null) return []
    if (entry.dir === "spawn") return [{ _tag: "Spawn", run: entry.run ?? 1 }]
    if (entry.dir === "in") {
      const user = inUser(entry.msg)
      if (user !== null) return [{ _tag: "User", text: user.message.content.map((b) => b.text ?? "").join("") }]
      if (inControl(entry.msg)?.request.subtype === "interrupt") return [{ _tag: "Interrupt" }]
      const answer = inAnswer(entry.msg)
      const response = answer?.response.response
      if (answer === null || response === undefined) return []
      return [{ _tag: "Answer", requestId: answer.response.request_id, ...response }]
    }
    if (entry.dir !== "out") return []
    const text = entry.line ?? jsonText(entry.msg)
    const decoded = decodeLine(text)
    return decoded._tag === "Success" ? [{ _tag: "Line", raw: text, line: decoded.success }] : []
  })

const answersOf = (request, given) => {
  if (request.type !== "question" || !Predicate.isObject(given)) return {}
  const o = {}
  for (const q of request.questions) {
    const found = given[q.question] ?? given[q.id]
    if (typeof found === "string") o[q.id] = [found]
    else if (Array.isArray(found)) o[q.id] = found.filter((x) => typeof x === "string")
  }
  return o
}

const resolutionOf = (request, answer) => {
  const allow = answer.behavior === "allow"
  if (request.type === "question") {
    if (!allow) return { outcome: "cancel", ...(answer.message === undefined ? {} : { message: answer.message }) }
    const input = answer.updatedInput
    return { outcome: "answer", answers: answersOf(request, Predicate.isObject(input) ? input["answers"] : undefined) }
  }
  if (!allow) return { outcome: "deny", ...(answer.message === undefined ? {} : { message: answer.message }) }
  const mode = (answer.updatedPermissions ?? []).flatMap((u) => (Predicate.isObject(u) && u["type"] === "setMode" && isMode(u["mode"]) ? [u["mode"]] : []))[0]
  return request.type === "plan" && mode !== undefined ? { outcome: "allow", permission_mode: C.toThreadPermissionMode(mode) } : { outcome: "allow" }
}

/** fixtures.test.ts's `replay`, each step's input and what it made recorded. */
const replay = (data, steps) => {
  const policy = data.fixture["permissions"]
  const asks = (tool) => policy === "ask" || tool === ASK_USER || tool === EXIT_PLAN
  let state = T.emptyState
  let snapshot = C.initialState({ id: thread, harness: "claude", status: "idle", created_at: at })
  const metas = new Map()
  const requests = new Map()
  const recorded = []
  let writeNo = 0
  let turn = false
  let stopping = false
  const appendOne = (events) => {
    for (const e of events) snapshot = C.applyEvents(snapshot, [{ ...e, thread_id: thread, seq: snapshot.seq + 1 }])
  }
  const board = (events) => {
    appendOne(events)
    state = T.observe(state, events)
  }
  for (const step of steps) {
    switch (step._tag) {
      case "Spawn":
        if (step.run > 1) stopping = false
        recorded.push({ step: { _tag: "Spawn", run: step.run } })
        break
      case "User": {
        let events = []
        if (step.text !== "/compact") {
          events = [
            {
              type: "item.added",
              item: { id: `legacy:${++writeNo}`, type: "user_message", text: step.text, created_at: at, ...(turn ? { steered: true } : {}) },
            },
          ]
          board(events)
        }
        turn = true
        recorded.push({ step: { _tag: "User", text: step.text }, events: events.map(newEvent) })
        break
      }
      case "Interrupt":
        stopping = true
        recorded.push({ step: { _tag: "Interrupt" } })
        break
      case "Answer": {
        const { _tag, ...answer } = step
        const request = requests.get(step.requestId)
        let events = []
        if (request !== undefined) {
          events = [{ type: "request.resolved", request_id: request.id, resolution: resolutionOf(request, step) }]
          board(events)
        }
        recorded.push({ step: { _tag: "Answer", ...answer }, events: events.map(newEvent) })
        break
      }
      case "Line": {
        const line = step.line
        if (line.type === "control_request" && line.request.subtype === "can_use_tool" && "tool_name" in line.request) {
          const prompt = line.request
          if (!asks(prompt.tool_name)) {
            recorded.push({ step: { _tag: "Line", raw: step.raw }, prompt: false })
            break
          }
          writeNo++
          const made = requestForPrompt(state, {
            id: line.request_id,
            tool_name: prompt.tool_name,
            input: prompt.input,
            tool_use_id: prompt.tool_use_id ?? undefined,
            created_at: at,
          })
          state = made.state
          let events = []
          if (made.request !== null) {
            requests.set(made.request.id, made.request)
            events = [{ type: "request.opened", request: made.request }]
            board(events)
          }
          recorded.push({ step: { _tag: "Line", raw: step.raw }, prompt: true, writeNo, events: events.map(newEvent), warnings: made.warnings })
          break
        }
        const ending = line.type === "result"
        const ctx = { writeNo: ++writeNo, at, ...(ending ? { turn: { cost: 0, stopping, compact: false } } : {}) }
        const t = T.translate(state, line, ctx)
        state = t.state
        appendOne(t.events)
        for (const [id, meta] of t.metas) metas.set(id, meta)
        recorded.push({
          step: { _tag: "Line", raw: step.raw },
          writeNo: ctx.writeNo,
          ...(ending ? { turn: ctx.turn } : {}),
          events: t.events.map(newEvent),
          metas: metasOf(t.metas),
          effects: t.effects,
          warnings: t.warnings,
        })
        if (ending) {
          turn = false
          stopping = false
        }
        break
      }
    }
  }
  return {
    name: data.name,
    permissions: policy ?? null,
    steps: recorded,
    items: snapshot.items.map(encodeItem),
    requests: snapshot.requests.map(encodeRequest),
    metas: metasOf(metas),
  }
}

let sessions = 0
for (const data of scenarios) {
  write(join(out, "sessions", `${data.name}.json`), replay(data, stepsOf(data)))
  sessions++
}

// ---- lines (lines.test.ts) ----------------------------------------------------------------------------------------

const decoded = (raw) => {
  const r = decodeLine(raw)
  if (r._tag === "Success") return { raw, line: r.success }
  const { issue: _issue, ...problem } = r.failure
  return { raw, problem }
}
const lineCases = [
  "a line that is not JSON",
  "[1, 2]",
  jsonText({ method: "turn/started", params: {} }),
  jsonText({ type: "system", subtype: "status", status: "requesting" }),
  jsonText({ type: "future_message", detail: "?" }),
  jsonText({ type: "system", subtype: "brand_new" }),
  jsonText({ type: "assistant", message: { content: "not a list" } }),
  jsonText({ type: "result", subtype: "success", num_turns: "one" }),
  jsonText({
    type: "assistant",
    session_id: "s1",
    parent_tool_use_id: null,
    message: {
      id: "m1",
      model: "claude-x",
      content: [
        { type: "tool_use", id: "t1", name: "Bash", input: { command: "ls", nested: [1, { a: null }] }, caller: { type: "direct" } },
        { type: "redacted_thinking", data: "…" },
        { type: "thinking", thinking: "hm", signature: "sig" },
      ],
      usage: { input_tokens: 2 },
      container: null,
      stop_details: null,
    },
    uuid: "u1",
    timestamp: "2026-11-01T00:00:00Z",
  }),
  // How Effect's unions and optional keys read: a block that doesn't read as its type is another block.
  '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"b"},{"type":"text"},{"type":"tool_use","id":"a","name":"b","input":null}]}}',
  '{"type":"user","message":{"content":[{"type":"tool_result","is_error":"x"},{"type":"tool_result","content":null,"is_error":null}]},"origin":null,"x":1}',
  '{"subtype":"init","session_id":"s","type":"system","model":null}',
  '{"type":"stream_event","event":{"type":"x","delta":{"text":1}}}',
  '{"type":"control_request","request_id":"r","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"a":1},"tool_use_id":null,"x":2}}',
  '{"type":"control_request","request_id":"r","request":{"subtype":"can_use_tool"}}',
  '{"type":"control_request","request_id":"r","request":{"subtype":"mcp_message","server_name":"huntaway","message":{"id":1}}}',
  '{"type":"system","subtype":"model_fallback","original_model":"a"}',
  '{"type":"system","subtype":"task_started","usage":{"x":1,"tool_uses":2},"patch":null}',
  '{"type":"user","message":{"content":"hi"},"isReplay":1}',
  '{"type":"user","message":{"content":"hi"},"session_id":null}',
  '{"type":"assistant","message":{"content":[{"type":5}]}}',
  '{"type":"control_response","response":{"subtype":"success","request_id":"x","response":null}}',
  '{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1}}',
  '{"type":"control_cancel_request","request_id":"c"}',
  '{"type":"system","subtype":"background_tasks_changed","tasks":[{"id":"b"}]}',
  '{"type":"system","subtype":"notification","key":"code-mode","text":"t","color":null}',
  '{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"auto","pre_tokens":5,"other":1}}',
  '{"type":"result","subtype":"success","modelUsage":{},"user_message_uuids":null,"total_cost_usd":0.25}',
]
const recordedLines = []
for (const data of scenarios) {
  for (const entry of data.session) {
    if (entry["dir"] !== "out") continue
    recordedLines.push(typeof entry["line"] === "string" ? entry["line"] : jsonText(entry["msg"]))
  }
}
write(join(out, "lines.json"), { cases: lineCases.map(decoded), recorded: recordedLines.map(decoded) })

// ---- translate.test.ts ---------------------------------------------------------------------------------------------

const atOf = (id) => C.Timestamp.make(`2026-11-01T00:00:${String(id % 60).padStart(2, "0")}.000Z`)
const msg = (id, raw, turn) => ({ _tag: "Line", id, raw, ...(turn === undefined ? {} : { turn }) })
const assistant = (id, parent, content) => msg(id, { type: "assistant", message: { content }, parent_tool_use_id: parent, session_id: "s1" })
const results = (id, parent, content) => msg(id, { type: "user", message: { content }, parent_tool_use_id: parent, session_id: "s1" })
const task = (id, fields) => msg(id, { type: "system", ...fields })
const result = (id, fields, turn) => msg(id, { type: "result", ...fields }, turn)
const userMessage = (id, text, extra = {}) => ({
  _tag: "Board",
  events: [{ type: "item.added", item: { id: `legacy:${id}`, type: "user_message", text, created_at: atOf(id), ...extra } }],
})
const prompt = (fields, resolution) => ({ _tag: "Prompt", prompt: fields, ...(resolution === undefined ? {} : { resolution }) })
const bash = (id, session, command) =>
  msg(id, { type: "assistant", session_id: session, message: { content: [{ type: "tool_use", id: "c", name: "Bash", input: { command } }] } })
const bashDenied = (id, session) =>
  msg(id, { type: "user", session_id: session, message: { content: [{ type: "tool_result", tool_use_id: "c", content: "Denied", is_error: true }] } })
const denied = (command) => prompt({ id: "r", tool_name: "Bash", input: { command }, tool_use_id: "c" }, { outcome: "deny" })
const stream = (event, parent = null) => ({ type: "stream_event", event, parent_tool_use_id: parent, session_id: "s1" })

/** translate.test.ts's `run`, each write and what it made recorded. */
const run = (writes) => {
  let state = T.emptyState
  let snapshot = C.initialState({ id: thread, harness: "claude", status: "idle", created_at: atOf(0) })
  const metas = new Map()
  const made = []
  const append = (events) => {
    for (const e of events) snapshot = C.applyEvents(snapshot, [{ ...e, thread_id: thread, seq: snapshot.seq + 1 }])
  }
  for (const w of writes) {
    if (w._tag === "Board") {
      append(w.events)
      state = T.observe(state, w.events)
      made.push({ write: { _tag: "Board", events: w.events.map(newEvent) }, events: w.events.map(newEvent) })
    } else if (w._tag === "Prompt") {
      const r = requestForPrompt(state, w.prompt)
      state = r.state
      const events = r.request === null ? [] : [{ type: "request.opened", request: r.request }]
      if (r.request !== null && w.resolution !== undefined) events.push({ type: "request.resolved", request_id: r.request.id, resolution: w.resolution })
      append(events)
      state = T.observe(state, events)
      made.push({
        write: { _tag: "Prompt", prompt: w.prompt, ...(w.resolution === undefined ? {} : { resolution: w.resolution }) },
        events: events.map(newEvent),
        warnings: r.warnings,
      })
    } else {
      const raw = jsonText(w.raw)
      const line = decodeLine(raw)
      const write = { _tag: "Line", id: w.id, raw, ...(w.turn === undefined ? {} : { turn: w.turn }) }
      if (line._tag === "Failure") {
        made.push({ write, events: [] })
        continue
      }
      const t = T.translate(state, line.success, { writeNo: w.id, at: atOf(w.id), ...(w.turn === undefined ? {} : { turn: w.turn }) })
      state = t.state
      append(t.events)
      for (const [id, meta] of t.metas) metas.set(id, meta)
      made.push({ write, events: t.events.map(newEvent), metas: metasOf(t.metas), effects: t.effects, warnings: t.warnings })
    }
  }
  return { made, items: snapshot.items.map(encodeItem), requests: snapshot.requests.map(encodeRequest), metas: metasOf(metas), session: state.session ?? null }
}

const long = "x".repeat(RESULT_MAX_BYTES + 5)
const big = "y".repeat(RESULT_MAX_BYTES + 1)
const fallback = { original_model: "claude-opus-5-5", fallback_model: "claude-opus-4-8", content: "Opus 4.8 is answering instead." }
const refused = "Code Mode (experimental) isn't available: for now claude -p and Agent SDK apps get it only on the Anthropic API."
const startAgain = [
  assistant(1, null, [{ type: "tool_use", id: "bg", name: "Agent", input: { description: "Away", run_in_background: true } }]),
  task(2, { subtype: "task_started", task_type: "local_agent", task_id: "k1", tool_use_id: "bg", is_backgrounded: true }),
  task(4, { subtype: "task_updated", task_id: "k1", patch: { status: "completed" } }),
  task(5, { subtype: "task_notification", task_id: "k1", status: "completed", summary: "Done" }),
]
const sendMessage = [
  assistant(1, null, [{ type: "tool_use", id: "fg", name: "Agent", input: { description: "Publish", prompt: "Go" } }]),
  task(2, { subtype: "task_started", task_type: "local_agent", task_id: "k1", tool_use_id: "fg", description: "Publish", is_backgrounded: false }),
  task(3, { subtype: "task_updated", task_id: "k1", patch: { status: "completed" } }),
  task(4, { subtype: "task_notification", task_id: "k1", tool_use_id: "fg", status: "completed" }),
  results(5, null, [{ type: "tool_result", tool_use_id: "fg", content: "Report" }]),
  assistant(6, null, [{ type: "tool_use", id: "sm", name: "SendMessage", input: { to: "k1", message: "Again" } }]),
  task(7, {
    subtype: "task_started",
    task_type: "local_agent",
    task_id: "k1",
    tool_use_id: "sm",
    description: "Publish",
    prompt: "Again",
    is_backgrounded: true,
  }),
  results(8, null, [{ type: "tool_result", tool_use_id: "sm", content: "Resuming agent k1" }]),
  task(9, { subtype: "task_progress", task_id: "k1", tool_use_id: "sm", description: "Reading a.md" }),
]
const agentMeta = { agentId: "x", resolvedModel: "haiku", agentType: "Explore", totalToolUseCount: 3, isAsync: true, status: "async_launched" }
const launched = (id) =>
  msg(id, { type: "user", message: { content: [{ type: "tool_result", tool_use_id: "ag", content: "Launched" }] }, tool_use_result: agentMeta })
const theAgent = assistant(2, null, [{ type: "tool_use", id: "ag", name: "Agent", input: { description: "Away" } }])
const echo = {
  type: "user",
  isReplay: true,
  uuid: "u9",
  parent_tool_use_id: null,
  origin: { kind: "task-notification" },
  message: { content: [{ type: "text", text: "<task-notification><task-id> b1 </task-id></task-notification>" }] },
}

/** Each history of translate.test.ts; `rebuilds: false` where it holds what a rebuild loses. */
const histories = {
  "converts a turn": [
    userMessage(1, "Fix the test", { metadata: { auto: true } }),
    assistant(2, null, [
      { type: "thinking", thinking: "Hmm" },
      { type: "text", text: "Looking" },
      { type: "tool_use", id: "tu1", name: "Bash", input: { command: "cargo test" } },
    ]),
    results(3, null, [{ type: "tool_result", tool_use_id: "tu1", content: [{ type: "text", text: "ok" }] }]),
    assistant(4, null, [{ type: "text", text: "  " }]),
    userMessage(5, "and the docs", { steered: true }),
    result(6, { subtype: "success", is_error: false, duration_ms: 1200, num_turns: 3, total_cost_usd: 0.5 }, { cost: 0.5, stopping: false, compact: false }),
  ],
  "subagents and their lines": [
    assistant(1, null, [{ type: "tool_use", id: "ag", name: "Agent", input: { description: "Look around", prompt: "Look", model: "haiku" } }]),
    task(2, { subtype: "task_started", task_type: "local_agent", task_id: "k1", tool_use_id: "ag", subagent_type: "Explore" }),
    results(3, "ag", [{ type: "text", text: "Look" }]),
    assistant(4, "ag", [{ type: "tool_use", id: "rd", name: "Read", input: { file_path: "/a" } }]),
    results(5, "ag", [{ type: "tool_result", tool_use_id: "rd", content: "text" }]),
    task(6, { subtype: "task_progress", task_id: "k1", description: "Reading /a", usage: { tool_uses: 1 } }),
    task(7, { subtype: "task_notification", task_id: "k1", status: "completed" }),
    msg(8, {
      type: "user",
      message: { content: [{ type: "tool_result", tool_use_id: "ag", content: "Found it" }] },
      tool_use_result: { agentId: "a1", agentType: "Explore", totalToolUseCount: 1, status: "completed" },
    }),
    assistant(9, null, [{ type: "tool_use", id: "sh", name: "Bash", input: { command: "ls" } }]),
    task(10, { subtype: "task_started", task_type: "local_bash", task_id: "k2", tool_use_id: "sh" }),
    task(11, { subtype: "task_notification", task_id: "k2", status: "completed" }),
    results(12, null, [{ type: "tool_result", tool_use_id: "sh", content: "a" }]),
    results(13, "ag", [{ type: "text", text: "[Request interrupted by user]" }]),
  ],
  "a background subagent and one that has not ended": [
    assistant(1, null, [{ type: "tool_use", id: "bg", name: "Agent", input: { description: "Away", run_in_background: true } }]),
    task(2, { subtype: "task_started", task_type: "local_agent", task_id: "k1", tool_use_id: "bg", is_backgrounded: true }),
    results(3, null, [{ type: "tool_result", tool_use_id: "bg", content: "Async agent launched successfully" }]),
    task(4, { subtype: "task_notification", task_id: "k1", status: "completed", summary: "Done away" }),
    assistant(5, null, [{ type: "tool_use", id: "bg2", name: "Agent", input: { description: "Lost" } }]),
    task(6, { subtype: "task_started", task_type: "local_agent", task_id: "k2", tool_use_id: "bg2", is_backgrounded: true }),
    results(7, null, [{ type: "tool_result", tool_use_id: "bg2", content: "Async agent launched successfully" }]),
  ],
  "a forked skill becomes a subagent": [
    assistant(1, null, [{ type: "tool_use", id: "sk", name: "Skill", input: { skill: "review" } }]),
    task(2, { subtype: "task_started", task_type: "local_agent", task_id: "k1", tool_use_id: "sk", description: "Review it" }),
    assistant(3, "sk", [{ type: "text", text: "Reviewing" }]),
    results(4, null, [{ type: "tool_result", tool_use_id: "sk", content: "Reviewed" }]),
  ],
  "prompts become requests, linked to their calls": [
    assistant(1, null, [{ type: "tool_use", id: "ag", name: "Task", input: {} }]),
    prompt({ id: "r1", tool_name: "Bash", input: { command: "rm -rf x" }, tool_use_id: "rm" }, { outcome: "deny", message: "No" }),
    assistant(3, "ag", [{ type: "tool_use", id: "rm", name: "Bash", input: { command: "rm -rf x" } }]),
    results(4, "ag", [{ type: "tool_result", tool_use_id: "rm", content: "No", is_error: true }]),
    prompt({ id: "r2", tool_name: EXIT_PLAN, input: { plan: "# Plan" }, tool_use_id: "pl" }),
    prompt({
      id: "r3",
      tool_name: ASK_USER,
      input: { questions: [{ question: "Which?", header: "Pick", options: [{ label: "A" }, { label: "B", description: "b" }], multiSelect: true }] },
    }),
    prompt({ id: "r4", tool_name: "Write", input: { file_path: "/f" } }),
    prompt({ id: "r5", tool_name: "delete_task", kind: "delete_task", input: { task: "X-1" } }),
    prompt({ id: "r6", tool_name: "mcp__gh__pr_merge", input: {} }),
    prompt({ id: "r7", tool_name: ASK_USER, input: { questions: [] } }),
    // Codex's questions, by their ids and their own flags.
    prompt({
      id: "r8",
      tool_name: "request_user_input",
      input: {
        questions: [
          { id: "q1", question: "Name?", isSecret: true },
          { question: "Why?", isOther: true },
        ],
      },
    }),
    // Claude's questions with the same text twice are told apart by their place.
    prompt({ id: "r9", tool_name: ASK_USER, input: { questions: [{ question: "Same?" }, { question: "Same?", options: ["yes", { label: 3 }] }] } }),
  ],
  "a prompt for a call that has come is for it": [
    assistant(1, null, [{ type: "tool_use", id: "c", name: "Bash", input: { command: "ls" } }]),
    prompt({ id: "r", tool_name: "Bash", input: { command: "ls" }, tool_use_id: "c" }),
  ],
  "a compaction and its summary": [
    task(1, { subtype: "compact_boundary", compact_metadata: { trigger: "manual", pre_tokens: 1234, post_tokens: 120 } }),
    msg(2, { type: "user", isSynthetic: true, message: { content: "Summary so far" } }),
    result(3, { subtype: "success", is_error: false, num_turns: 0 }, { cost: 0.01, stopping: false, compact: true }),
    result(4, { subtype: "error_during_execution", is_error: true }, { cost: 0, stopping: true, compact: false }),
    result(5, { subtype: "error_max_turns", is_error: true }),
  ],
  "a model fallback warns in the thread and tells the run (HE-59)": [
    task(1, { subtype: "model_refusal_fallback", scope: "session", ...fallback }),
    msg(2, { type: "assistant", session_id: "s1", message: { model: "claude-opus-4-8", content: [{ type: "text", text: "On it" }] } }),
    task(3, { subtype: "model_refusal_fallback", scope: "local", ...fallback }),
    task(4, { subtype: "model_fallback", original_model: "claude-opus-5-5", fallback_model: "claude-sonnet-4-5-20250929" }),
    msg(5, { type: "assistant", session_id: "s1", message: { model: "<synthetic>", content: [{ type: "text", text: "API Error" }] } }),
  ],
  "Claude Code's notice about Code Mode is shown, and its other notifications aren't (HE-107)": [
    task(1, { subtype: "notification", key: "code-mode-opt-in", text: refused, priority: "high", color: "warning" }),
    task(2, { subtype: "notification", key: "code-mode-opt-in", text: "Code Mode is on." }),
    task(3, { subtype: "notification", key: "something-else", text: "Not for the thread", color: "warning" }),
  ],
  "a subagent that runs again keeps when it first ended until it does": startAgain,
  "a subagent that runs again, continued": [...startAgain, task(6, { subtype: "task_updated", task_id: "k1", patch: { status: "running" } })],
  "a subagent continued by SendMessage runs again on its own call (HE-115)": sendMessage,
  "a subagent continued by SendMessage, done": [
    ...sendMessage,
    task(10, { subtype: "task_updated", task_id: "k1", patch: { status: "completed" } }),
    task(11, { subtype: "task_notification", task_id: "k1", tool_use_id: "sm", status: "completed", usage: { tool_uses: 4 } }),
  ],
  "what the history doesn't say": {
    rebuilds: false,
    writes: [
      results(1, null, [{ type: "tool_result", tool_use_id: "early", content: "first" }]),
      assistant(2, null, [
        { type: "tool_use", id: "early", name: "Read", input: {} },
        { type: "tool_use", id: "open", name: "Grep", input: { pattern: "x" } },
      ]),
      results(3, null, [{ type: "tool_result", tool_use_id: "early", content: "?" }]),
      assistant(4, null, [{ type: "tool_use", id: "early", name: "Read", input: {} }]),
      results(5, null, [{ type: "tool_result", tool_use_id: "early", content: long }]),
      assistant(6, "missing", [{ type: "text", text: "orphan" }]),
      task(7, { subtype: "task_updated", task_id: "never" }),
      task(8, { subtype: "hook_response" }),
      results(9, null, [{ type: "text", text: "[Request interrupted by user]" }]),
      results(10, null, [{ type: "text", text: "Who said this?" }]),
    ],
  },
  "what waits for its call": {
    rebuilds: false,
    writes: [
      results(1, null, [{ type: "tool_result", tool_use_id: "early", content: "first" }]),
      assistant(2, null, [{ type: "tool_use", id: "early", name: "Read", input: {} }]),
    ],
  },
  "Codex's file changes are edits": [
    assistant(1, null, [
      {
        type: "tool_use",
        id: "p",
        name: "ApplyPatch",
        input: {
          changes: [
            { path: "/a.rs", kind: "add", diff: "+x" },
            { path: "/b.rs", kind: "update", move_path: "/c.rs", diff: "@@" },
          ],
        },
      },
    ]),
  ],
  "a prompt before a call with a reused id is for that call": {
    rebuilds: false,
    writes: [
      assistant(1, null, [{ type: "tool_use", id: "c", name: "Bash", input: { command: "ls" } }]),
      results(2, null, [{ type: "tool_result", tool_use_id: "c", content: "a" }]),
      prompt({ id: "r1", tool_name: "Bash", input: { command: "rm x" }, tool_use_id: "c" }, { outcome: "deny" }),
      assistant(4, "ag", [{ type: "tool_use", id: "c", name: "Bash", input: { command: "rm x" } }]),
      results(5, "ag", [{ type: "tool_result", tool_use_id: "c", content: "Denied", is_error: true }]),
      prompt({ id: "r2", tool_name: "Bash", input: {}, tool_use_id: "c" }, { outcome: "allow" }),
    ],
  },
  "a subagent's compaction and its summary stay in it": [
    assistant(1, null, [{ type: "tool_use", id: "ag", name: "Agent", input: {} }]),
    task(2, { subtype: "compact_boundary", parent_tool_use_id: "ag", compact_metadata: { trigger: "auto" } }),
    assistant(3, null, [{ type: "text", text: "Meanwhile" }]),
    msg(4, { type: "user", isSynthetic: true, parent_tool_use_id: "ag", message: { content: "Child summary" } }),
    results(5, null, [{ type: "tool_result", tool_use_id: "ag", content: "done" }]),
  ],
  "calls with one id in two subagents get their own results": [
    assistant(1, null, [
      { type: "tool_use", id: "a", name: "Agent", input: {} },
      { type: "tool_use", id: "b", name: "Agent", input: {} },
    ]),
    assistant(2, "a", [{ type: "tool_use", id: "c", name: "Bash", input: { command: "ls a" } }]),
    assistant(3, "b", [{ type: "tool_use", id: "c", name: "Bash", input: { command: "ls b" } }]),
    results(4, "a", [{ type: "tool_result", tool_use_id: "c", content: "out a" }]),
    results(5, "b", [{ type: "tool_result", tool_use_id: "c", content: "out b" }]),
  ],
  "a result two calls with its id wait for goes to neither": [
    assistant(1, null, [{ type: "tool_use", id: "c", name: "Bash", input: { command: "one" } }]),
    assistant(2, null, [{ type: "tool_use", id: "c", name: "Bash", input: { command: "two" } }]),
    results(3, null, [{ type: "tool_result", tool_use_id: "c", content: "which?" }]),
  ],
  "a prompt before a reused id whose first call never returned: its input tells": {
    rebuilds: false,
    writes: [bash(1, "s1", "ls"), denied("rm x"), bash(3, "s2", "rm x"), bashDenied(4, "s2")],
  },
  "a prompt before a reused id whose first call never returned: the same input": [
    bash(1, "s1", "rm x"),
    denied("rm x"),
    bash(3, "s2", "rm x"),
    bashDenied(4, "s2"),
  ],
  "a subagent's compaction and summary before its call": {
    rebuilds: false,
    writes: [
      task(1, { subtype: "compact_boundary", compact_metadata: { trigger: "auto" } }),
      task(2, { subtype: "compact_boundary", parent_tool_use_id: "ag", compact_metadata: { trigger: "auto" } }),
      msg(3, { type: "user", isSynthetic: true, parent_tool_use_id: "ag", message: { content: "Child summary" } }),
      assistant(4, null, [{ type: "tool_use", id: "ag", name: "Agent", input: {} }]),
      results(5, null, [{ type: "tool_result", tool_use_id: "ag", content: "done" }]),
    ],
  },
  "a result before its Agent call keeps what the board kept of it: early": { rebuilds: false, writes: [launched(1), theAgent] },
  "a result before its Agent call keeps what the board kept of it: in order": [theAgent, launched(3)],
  "a prompt before two calls with its id is for the one with its input": {
    rebuilds: false,
    writes: [
      assistant(1, null, [
        { type: "tool_use", id: "a", name: "Agent", input: {} },
        { type: "tool_use", id: "b", name: "Agent", input: {} },
      ]),
      assistant(3, "a", [{ type: "tool_use", id: "c", name: "Bash", input: { command: "ls a" } }]),
      prompt({ id: "r", tool_name: "Bash", input: { command: "ls b" }, tool_use_id: "c" }, { outcome: "deny" }),
      assistant(5, "b", [{ type: "tool_use", id: "c", name: "Bash", input: { command: "ls b" } }]),
      results(6, "a", [{ type: "tool_result", tool_use_id: "c", content: "out a" }]),
      results(7, "b", [{ type: "tool_result", tool_use_id: "c", content: "Denied", is_error: true }]),
      prompt({ id: "r2", tool_name: "Bash", input: { command: "ls c" }, tool_use_id: "c" }, { outcome: "allow" }),
    ],
  },
  "a prompt matching no call with its reused id is for none": {
    rebuilds: false,
    writes: [
      bash(1, "s1", "ls a"),
      msg(2, { type: "user", session_id: "s1", message: { content: [{ type: "tool_result", tool_use_id: "c", content: "a" }] } }),
      prompt({ id: "r", tool_name: "Bash", input: { command: "rm c" }, tool_use_id: "c" }, { outcome: "deny" }),
      bash(4, "s2", "ls b"),
      bashDenied(5, "s2"),
    ],
  },
  "what a turn ended by saying, and what the board knows of items": [
    userMessage(1, "Go"),
    assistant(2, null, [{ type: "text", text: "Done." }]),
    result(3, { subtype: "success", result: "Done.", num_turns: 1 }),
    result(4, { subtype: "success", result: "The report is in.", num_turns: 1 }),
    result(5, { subtype: "error_during_execution", is_error: true, result: "Boom" }),
    assistant(6, null, [{ type: "tool_use", id: "a1", name: "Agent", input: { description: "d" } }]),
    task(7, {
      subtype: "task_started",
      task_id: "t1",
      tool_use_id: "a1",
      task_type: "local_agent",
      session_id: "s1",
      description: "Look",
      prompt: "Look at it",
    }),
    userMessage(8, "Start working on this task."),
  ],
  "a rebuild mid-turn knows what the turn said": [
    userMessage(1, "Go"),
    assistant(2, null, [
      { type: "text", text: "One" },
      { type: "tool_use", id: "x", name: "Read", input: {} },
      { type: "text", text: "Two" },
    ]),
    results(3, null, [{ type: "tool_result", tool_use_id: "x", content: "" }]),
    result(4, { subtype: "success", result: "One\nTwo", num_turns: 1 }),
  ],
  "an API error is a notice with a code, in its conversation": [
    msg(1, {
      type: "assistant",
      parent_tool_use_id: null,
      session_id: "s1",
      uuid: "u1",
      message: { content: [{ type: "text", text: "You've hit your limit" }] },
      is_api_error_message: true,
      error: "rate_limit",
      api_error: "usage_limit_reached",
      api_error_params: { rate_limit_info: { status: "rejected", resetsAt: 1 } },
    }),
  ],
  "tool results as the old `slim` kept them": [
    assistant(1, null, [
      { type: "tool_use", id: "r", name: "Read", input: { file_path: "/p.png" } },
      { type: "tool_use", id: "b", name: "Bash", input: { command: "cat" } },
    ]),
    msg(2, {
      type: "user",
      message: {
        content: [
          {
            type: "tool_result",
            tool_use_id: "r",
            content: [
              { type: "image", source: {} },
              { type: "text", text: "a picture" },
            ],
          },
          { type: "tool_result", tool_use_id: "b", content: [{ type: "text", text: big }] },
        ],
      },
      tool_use_result: { status: "failed" },
    }),
  ],
  // What a line tells the run.
  "init: the session, and a turn starting": [
    msg(1, { type: "system", subtype: "init", session_id: "s1", tools: ["Bash"] }),
    msg(2, { type: "system", subtype: "init", session_id: "s2", tools: ["REPL", "Poll", "Bash"] }),
  ],
  "the stream: the reply being written, never stored, and only the main conversation's": {
    rebuilds: false,
    writes: [
      msg(1, stream({ type: "message_start", message: {} })),
      msg(2, stream({ type: "content_block_start", index: 0, content_block: { type: "text", text: "" } })),
      msg(3, stream({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "Hel" } })),
      msg(4, stream({ type: "content_block_delta", index: 0, delta: { type: "input_json_delta", partial_json: "{" } })),
      msg(5, stream({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "lo" } }, "ag")),
      msg(6, stream({ type: "message_stop" })),
    ],
  },
  "an echoed message: its uuid, and the background task it told of": [
    msg(1, echo),
    msg(2, { type: "user", isReplay: true, uuid: "u8", message: { content: "Go on" } }),
  ],
  "rate limits": [msg(1, { type: "rate_limit_event", rate_limit_info: { status: "allowed" } })],
  "a result: how the turn ended": [
    msg(1, { type: "result", subtype: "success", is_error: true, result: "You've hit your limit", api_error: "usage_limit_reached" }),
    msg(2, { type: "result", subtype: "success", result: "ok" }),
  ],
}

const resultCases = [
  { subtype: "success", result: "fine" },
  { subtype: "success", is_error: true, result: "Nope" },
  { subtype: "error_during_execution", errors: ["a", 1, "b"] },
  { subtype: "error_max_turns" },
  { is_error: true },
  { subtype: "success", num_turns: 0, origin: { kind: "task-notification" } },
  { subtype: "success", num_turns: 1, origin: { kind: "task-notification" } },
  { subtype: "success", num_turns: 1, user_message_uuids: ["x"] },
  { subtype: "success", num_turns: 1 },
  { subtype: "success", num_turns: 1, origin: null, user_message_uuids: [] },
  { subtype: "success", total_cost_usd: 0.25, session_id: "s", modelUsage: { m: {} } },
  { subtype: "success", total_cost_usd: 0, modelUsage: {} },
].map((fields) => {
  const raw = jsonText({ type: "result", ...fields })
  const line = decodeLine(raw).success
  const foreign = []
  for (const sawResult of [false, true])
    for (const awaiting of [false, true]) foreign.push([sawResult, awaiting, T.isForeignResult(line, { sawResult, awaiting })])
  return { raw, resultError: T.resultError(line), turnCost: T.turnCost(line), foreign }
})

const translateCases = Object.entries(histories).map(([name, h]) => {
  const { writes, rebuilds } = Array.isArray(h) ? { writes: h, rebuilds: true } : h
  return { name, rebuilds, ...run(writes) }
})
write(join(out, "translate.json"), { histories: translateCases, results: resultCases })

// ---- launch.test.ts ------------------------------------------------------------------------------------------------

const overrides = {
  "a task's first run": {},
  "a resumed session with a model and effort": { effort: "ultra" },
  "auto mode": { permissionMode: "auto" },
  "bypass without rules": { permissionMode: "bypassPermissions" },
  "plan mode with minimal effort": { permissionMode: "plan", effort: "minimal" },
  "a merging task": {},
  "a compaction": { kind: "compact" },
  "a labelled task": { addDirs: ["/data/documents/TASK"] },
  "a review thread": {},
  "a scratch task": {},
  "a config with its own folder and a proxy": {
    configDir: "~/.claude-work",
    apiEnv: [
      ["ANTHROPIC_BASE_URL", "https://proxy.example/v1"],
      ["ANTHROPIC_AUTH_TOKEN", "k-123"],
      ["ANTHROPIC_API_KEY", ""],
    ],
  },
  "the assistant, with the default approval rules": { rules: defaultRuleSet() },
  "the assistant in bypass, with rules that ask and refuse": {
    permissionMode: "bypassPermissions",
    rules: {
      rules: [
        { tool: "Bash", decision: "ask" },
        { tool: "WebFetch", decision: "never" },
        { tool: "mcp__github__*", decision: "ask" },
        { tool: "mcp__huntaway__create_task", decision: "ask" },
      ],
      expiry_minutes: 30,
    },
  },
}
const inputOf = (golden, own) => ({
  run: "RUN",
  runDir: "/data/runs/RUN",
  kind: "prompt",
  task: { id: "TASK", ...golden.task },
  cwd: golden.expected.cwd,
  program: "claude",
  exe: "/opt/huntaway/bin/huntaway",
  home: "/home/me",
  configDir: null,
  apiEnv: [],
  telemetryEnv: [],
  tmp: "/tmp/ha-0/TASKTMP",
  resumeAt: null,
  model: "opus",
  effort: "high",
  permissionMode: "default",
  rules: null,
  tools: noRunTools,
  served: { gh: true, desktop: false, plugins: [{ name: "docs", preApproved: true }] },
  githubAccount: null,
  addDirs: [],
  attachmentDirs: [],
  prompt: golden.promptText,
  promptId: "PROMPT",
  systemPrompt: "",
  mcp: { url: "/api/mcp/RUN/", secret: "SECRET", manifest: golden.manifest },
  ...own,
})
const first = launchGoldens["a task's first run"]
const firstInput = (own) => inputOf(first, own)
const resumed = (own) => {
  const input = firstInput(own)
  return { ...input, task: { ...input.task, session_id: "s1" } }
}
const launches = [
  ...Object.entries(launchGoldens).map(([name, golden]) => [name, inputOf(golden, overrides[name] ?? {})]),
  ["no launcher, no servers", firstInput({ exe: null, served: { gh: false, desktop: false } })],
  ["an output style beside the hooks", firstInput({ outputStyle: "Explanatory" })],
  ["an output style alone", firstInput({ exe: null, outputStyle: "Learning" })],
  ["a learning builder", firstInput({ model: "sonnet", builder: { model: "claude-opus-5-5", inProject: true } })],
  [
    "a learning builder of no project",
    {
      ...firstInput({ builder: { model: "haiku", inProject: false } }),
      task: { id: "TASK", kind: "task", merging: false, session_id: null, task_type: "learning" },
    },
  ],
  ["no builder", firstInput({ builder: null })],
  ["Code Mode beside the hooks", firstInput({ codeMode: true })],
  ["Code Mode alone", firstInput({ exe: null, codeMode: true })],
  ["Code Mode off", firstInput({ codeMode: false })],
  ["a resumed Code Mode session, the experiment off", resumed({ codeMode: false, sessionCodeMode: true, resumeAt: "u-7" })],
  ["a resumed session without Code Mode, the experiment on", resumed({ codeMode: true, sessionCodeMode: false })],
  ["a new conversation goes by the experiment alone", firstInput({ codeMode: false, sessionCodeMode: true })],
  [
    "the plugins' servers",
    firstInput({
      tools: { ...noRunTools, disallowed: ["mcp__off"] },
      served: {
        gh: false,
        desktop: false,
        plugins: [
          { name: "notes", preApproved: true },
          { name: "asks", preApproved: false },
          { name: "off", preApproved: true },
        ],
      },
    }),
  ],
  ["every server, in auto mode", firstInput({ permissionMode: "auto", served: { gh: true, desktop: true, spaces: true, browser: true, plugins: [] } })],
  [
    "a reviewer with every server",
    {
      ...inputOf(launchGoldens["a review thread"], { served: { gh: true, desktop: true, spaces: true, browser: true } }),
      githubAccount: "me-at-work",
    },
  ],
  [
    "a project's own tools and servers",
    firstInput({
      tools: {
        skills_dir: "/repo/.skills",
        mcp_servers: { gh: { type: "stdio", command: "gh-mcp" }, huntaway: { type: "http" }, notes: { command: "n", args: ["x"] } },
        allowed: ["Bash(ls:*)"],
        disallowed: ["mcp__desktop", "WebSearch"],
      },
      served: { gh: true, desktop: true, plugins: [{ name: "notes", preApproved: true }] },
      attachmentDirs: ["/data/attachments/a", "/data/attachments/b"],
      tmp: null,
      model: null,
      effort: null,
      telemetryEnv: [["OTEL_EXPORTER", "x"]],
    }),
  ],
  // HE-145: Claude in Chrome, but for a review, a compaction and a project that turns it off or has its own.
  ["Claude in Chrome", firstInput({ chrome: true })],
  ["Claude in Chrome, the experiment off", firstInput({ chrome: false })],
  ["Claude in Chrome with a learning builder", firstInput({ chrome: true, builder: { model: "haiku", inProject: true } })],
  ["a resumed session with Claude in Chrome", resumed({ chrome: true, model: null, effort: null })],
  ["a review with Claude in Chrome on", inputOf(launchGoldens["a review thread"], { chrome: true })],
  ["a compaction with Claude in Chrome on", inputOf(launchGoldens["a compaction"], { kind: "compact", chrome: true })],
  ["a project that turns Claude in Chrome off", firstInput({ chrome: true, tools: { ...noRunTools, disallowed: ["mcp__claude-in-chrome"] } })],
  [
    "a project with a claude-in-chrome server of its own",
    firstInput({ chrome: true, tools: { ...noRunTools, mcp_servers: { "claude-in-chrome": { command: "mine" } } } }),
  ],
  ["a compaction in plan mode with rules", firstInput({ kind: "compact", permissionMode: "plan", rules: defaultRuleSet() })],
]
const launchCases = []
for (const [name, input] of launches) {
  const spec = Effect.runSync(claudeLaunch(input))
  launchCases.push({
    name,
    input,
    expected: {
      program: spec.program,
      args: spec.args,
      env: spec.env,
      cwd: spec.cwd,
      configDir: spec.configDir,
      prompt: spec.prompt,
      input: spec.input,
      promptId: spec.promptId,
      systemPrompt: spec.systemPrompt,
      mcpServers: spec.mcpServers,
      mcpRun: spec.mcpRun,
    },
  })
}
write(join(out, "launch.json"), launchCases)

console.log(
  `recorded ${sessions} sessions, ${lineCases.length + recordedLines.length} lines, ${translateCases.length} histories, ${launchCases.length} launches`,
)
