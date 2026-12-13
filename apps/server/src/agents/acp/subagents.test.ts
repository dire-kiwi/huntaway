import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { applyEvents, initialState as threadState, TaskId, Timestamp } from "@huntaway/contracts"
import type { Item, SavedEvent, Snapshot, ToolCall } from "@huntaway/contracts"
import { Effect, FileSystem, Option, Result } from "effect"
import { jsonText } from "../claude/tools.ts"
import { decodeLine } from "../codex/lines.ts"
import type { CodexLine } from "../codex/lines.ts"
import { classify } from "../codex/requests.ts"
import { emptyState, numbered, translate } from "../codex/translate.ts"
import type { CodexEffect, CodexState } from "../codex/translate.ts"
import { makeSubagentWatcher } from "./adapter/subagents.ts"
import { answerPermission, askPermission, endTurn, initialState, markSubagentWatched, startTurn, threadStarted, update } from "./map.ts"
import type { AcpState, Line, Pending } from "./map.ts"
import { decodePermission, sessionUpdate } from "./protocol.ts"
import {
  decodeTranscriptArgs,
  fileUriToPath,
  fullTranscriptPath,
  initialParentTranscriptState,
  initialSubagentTranscriptState,
  isFullTranscript,
  parseBackgroundTaskId,
  parseCreatedSubagent,
  parseIncomingMessage,
  parseTranscriptLine,
  siblingTranscriptPath,
  stepParentTranscript,
  stepSubagentTranscript,
  subagentClosedLine,
  subagentStartedLines,
  transcriptPaths,
  unescapeTruncatedJsonString,
} from "./subagents.ts"

const at = Timestamp.make("2026-12-13T03:45:00.000Z")
const truncJson = (s: string, keep: number) => `${jsonText(s).slice(0, keep)}\n<truncated ${s.length - keep} bytes>`

class Harness {
  state: AcpState = initialState("r1", "sess-1")
  codex: CodexState = emptyState
  snapshot: Snapshot = threadState({ id: TaskId.make("t"), harness: "codex", status: "running", created_at: at })
  session: string | null = null
  writeNo = 0
  readonly lines: Array<CodexLine> = []
  readonly effects: Array<CodexEffect> = []

  constructor() {
    this.out([threadStarted(this.state)])
  }

  out(lines: ReadonlyArray<Line>): void {
    for (const l of lines) {
      const decoded = decodeLine(jsonText(l))
      if (Result.isFailure(decoded)) assert.fail(`${jsonText(l)}: ${jsonText(decoded.failure)}`)
      const line = decoded.success
      this.lines.push(line)
      const t = translate(this.codex, line, {
        session: this.session,
        compact: false,
        at,
        writeNo: numbered(line) ? ++this.writeNo : 0,
        stopping: false,
        sawResult: false,
      })
      this.codex = t.state
      for (const e of t.events) {
        this.snapshot = applyEvents(this.snapshot, [{ ...e, thread_id: TaskId.make("t"), seq: this.snapshot.seq + 1 } satisfies SavedEvent])
      }
      this.effects.push(...t.effects)
      for (const e of t.effects) if (e._tag === "SessionStarted") this.session = e.sessionId
    }
  }

  step(s: { readonly state: AcpState; readonly lines: ReadonlyArray<Line> }): void {
    this.state = s.state
    this.out(s.lines)
  }

  turn(): void {
    this.step(startTurn(this.state))
  }

  acp(u: unknown): void {
    const decoded = Option.getOrUndefined(sessionUpdate(u))
    if (decoded === undefined) assert.fail(`not an update: ${jsonText(u)}`)
    this.step(update(this.state, decoded))
  }

  ask(acpId: number, params: unknown): Pending {
    const req = Option.getOrUndefined(decodePermission(params))
    if (req === undefined) assert.fail("not a permission request")
    const asked = askPermission(this.state, acpId, req)
    this.step(asked)
    return asked.pending
  }

  get items(): ReadonlyArray<Item> {
    return this.snapshot.items
  }
}

const OPTIONS = [
  { optionId: "allow", name: "Allow", kind: "allow_once" },
  { optionId: "deny", name: "Deny", kind: "reject_once" },
]

describe("ACP invoke_subagent mapping (HE-170)", () => {
  it("maps Antigravity invoke_subagent to a Codex subagent instead of an acp dynamicToolCall", () => {
    const h = new Harness()
    h.turn()
    const rawInput = {
      TypeName: "research",
      Role: "Codebase Auditor",
      Model: "flash_lite",
      Prompt: "Audit apps/server for dead code.",
    }
    h.acp({
      sessionUpdate: "tool_call",
      toolCallId: "call_1",
      name: "invoke_subagent",
      title: "Run invoke_subagent",
      kind: "other",
      status: "in_progress",
      rawInput,
    })
    // No raw dynamicToolCall emitted while starting.
    assert.strictEqual(h.items.length, 0)
    h.acp({
      sessionUpdate: "tool_call_update",
      toolCallId: "call_1",
      name: "invoke_subagent",
      title: "Run invoke_subagent",
      kind: "other",
      status: "completed",
      rawInput,
    })
    const calls = h.items.filter((i): i is ToolCall => i.type === "tool_call")
    assert.strictEqual(calls.length, 1)
    const sub = calls[0] ?? assert.fail("no subagent call")
    assert.deepStrictEqual([sub.id, sub.name, sub.kind, sub.title], ["codex-agent-r1:sub:call_1", "Agent", "subagent", "Codebase Auditor"])
    assert.deepStrictEqual(sub.metadata, { description: "Codebase Auditor", prompt: "Audit apps/server for dead code." })
    assert.deepStrictEqual(sub.subagent, { status: "running", background: true, agent_type: "research", model: "flash_lite" })
    // Unwatched subagent settles when the parent turn completes so it does not stay spinning.
    h.step(endTurn(h.state, { _tag: "Stopped", stopReason: "end_turn", usage: null }))
    const after = h.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === sub.id)
    assert.strictEqual(after?.subagent?.status, "completed")
  })

  it("uses conversationId when present, keeps watched subagents running across turn end, and handles send_message + manage_subagents kill", () => {
    const h = new Harness()
    h.turn()
    h.acp({
      sessionUpdate: "tool_call",
      toolCallId: "call_2",
      name: "invoke_subagent",
      kind: "other",
      status: "completed",
      rawInput: { TypeName: "self", Role: "Worker", Model: "inherit", Prompt: "Refactor module." },
      rawOutput: { conversationId: "conv-abc" },
    })
    h.state = markSubagentWatched(h.state, "call_2", "conv-abc")
    const sub = h.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === "codex-agent-conv-abc")
    assert.deepStrictEqual(sub?.subagent, { status: "running", background: true, agent_type: "self" })
    assert.strictEqual(sub?.title, "Worker")

    // Watched subagents are owned by the transcript watcher and stay running when a turn ends.
    h.step(endTurn(h.state, { _tag: "Stopped", stopReason: "end_turn", usage: null }))
    assert.strictEqual(h.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === "codex-agent-conv-abc")?.subagent?.status, "running")

    // Kill via manage_subagents marks it stopped; send_message flips it back to running.
    h.turn()
    h.acp({
      sessionUpdate: "tool_call",
      toolCallId: "kill_1",
      name: "manage_subagents",
      kind: "other",
      status: "completed",
      rawInput: { Action: "kill", ConversationIds: ["conv-abc"] },
    })
    assert.strictEqual(h.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === "codex-agent-conv-abc")?.subagent?.status, "stopped")
    h.acp({
      sessionUpdate: "tool_call",
      toolCallId: "msg_1",
      name: "send_message",
      kind: "other",
      status: "completed",
      rawInput: { Recipient: "conv-abc", Message: "Continue." },
    })
    assert.strictEqual(h.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === "codex-agent-conv-abc")?.subagent?.status, "running")
  })

  it("asks permission for invoke_subagent as Agent, and a declined or failed call creates no subagent", () => {
    const h = new Harness()
    h.turn()
    const rawInput = { TypeName: "self", Role: "Writer", Prompt: "Edit files." }
    const p = h.ask(1, {
      toolCall: { toolCallId: "call_deny", name: "invoke_subagent", title: "Run invoke_subagent", kind: "other", rawInput },
      options: OPTIONS,
    })
    const req = h.lines.find((l): l is CodexLine & { readonly _tag: "Request" } => l._tag === "Request")
    const classified = classify(req?.request ?? assert.fail("no request"))
    assert.strictEqual(classified._tag === "Prompt" ? classified.tool_name : classified._tag, "Agent")
    const answered = answerPermission(h.state, p, { result: { decision: "decline" } })
    h.state = answered.state
    h.acp({ sessionUpdate: "tool_call_update", toolCallId: "call_deny", status: "failed" })
    assert.deepStrictEqual(
      h.items.filter((i): i is ToolCall => i.type === "tool_call").map((c) => [c.name, c.kind, c.status]),
      [["spawnAgent", "other", "failed"]],
    )
  })
})

describe("Antigravity transcript parsing and child-thread translation (HE-170)", () => {
  it("parses Created the following subagent, file URIs, incoming messages, and transcript paths", () => {
    const created = parseCreatedSubagent(
      'Created the following subagent:\n{\n  "conversationId":  "sub-123",\n  "logAbsoluteUri":  "file:///home/ivan/.gemini/antigravity-cli/brain/sub-123/.system_generated/logs/transcript.jsonl"\n}\nThe subagent will send you a message.',
    )
    assert.deepStrictEqual(created, {
      conversationId: "sub-123",
      logPath: "/home/ivan/.gemini/antigravity-cli/brain/sub-123/.system_generated/logs/transcript.jsonl",
    })
    assert.strictEqual(fileUriToPath("file:///tmp/a%20b/t.jsonl"), "/tmp/a b/t.jsonl")
    assert.strictEqual(fileUriToPath("https://example.com/x"), null)
    assert.deepStrictEqual(transcriptPaths("sess-1", ["/home/u/.gemini", "/home/u/.gemini/"]), [
      "/home/u/.gemini/antigravity-cli/brain/sess-1/.system_generated/logs/transcript_full.jsonl",
      "/home/u/.gemini/antigravity-acp/brain/sess-1/.system_generated/logs/transcript_full.jsonl",
      "/home/u/.gemini/antigravity-cli/brain/sess-1/.system_generated/logs/transcript.jsonl",
      "/home/u/.gemini/antigravity-acp/brain/sess-1/.system_generated/logs/transcript.jsonl",
    ])
    assert.strictEqual(
      fullTranscriptPath("/home/u/.gemini/antigravity-cli/brain/s/.system_generated/logs/transcript.jsonl"),
      "/home/u/.gemini/antigravity-cli/brain/s/.system_generated/logs/transcript_full.jsonl",
    )
    assert.isTrue(isFullTranscript("/x/transcript_full.jsonl"))
    assert.isFalse(isFullTranscript("/x/transcript.jsonl"))
    assert.strictEqual(
      siblingTranscriptPath("/home/u/.gemini/antigravity-cli/brain/parent/.system_generated/logs/transcript.jsonl", "child-1"),
      "/home/u/.gemini/antigravity-cli/brain/child-1/.system_generated/logs/transcript.jsonl",
    )
    assert.deepStrictEqual(decodeTranscriptArgs({ CommandLine: '"echo hi"', WaitMsBeforeAsync: "5000", IsDaemon: "false", raw: "plain" }), {
      CommandLine: "echo hi",
      WaitMsBeforeAsync: 5000,
      IsDaemon: false,
      raw: "plain",
    })
    // Full transcripts already have decoded values; strings that look like JSON must not be parsed.
    assert.deepStrictEqual(decodeTranscriptArgs({ Message: '"quoted"', Flag: "true", Count: 5000, Nested: { ok: true } }, true), {
      Message: '"quoted"',
      Flag: "true",
      Count: 5000,
      Nested: { ok: true },
    })
    assert.strictEqual(
      unescapeTruncatedJsonString('"Wave 1B complete.\\n\\n### Summary\\n\\"quoted\\"\\u0021\\\n<truncated 1178 bytes>'),
      'Wave 1B complete.\n\n### Summary\n"quoted"!\n<truncated 1178 bytes>',
    )
    assert.strictEqual(
      parseBackgroundTaskId("Created At: t\nTool is running as a background task with task id: sub-1/task-82\nTask Description: vp check\n"),
      "sub-1/task-82",
    )
    assert.deepStrictEqual(
      parseIncomingMessage(
        "<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-13T03:35:37Z sender=sub-123 priority=MESSAGE_PRIORITY_HIGH content=Line 1\nLine 2\n</SYSTEM_MESSAGE>",
      ),
      { sender: "sub-123", content: "Line 1\nLine 2" },
    )
  })

  it("extracts parallel spawns and incoming replies from parent transcript steps", () => {
    let ps = initialParentTranscriptState
    const rawLines = [
      jsonText({
        step_index: 1,
        type: "PLANNER_RESPONSE",
        status: "DONE",
        tool_calls: [
          { name: "invoke_subagent", args: { Role: '"Reader"', TypeName: '"research"', Prompt: '"Read a"', Model: '"flash_lite"' } },
          { name: "invoke_subagent", args: { Role: '"Checker"', TypeName: '"research"', Prompt: '"Check b"' } },
        ],
      }),
      jsonText({
        step_index: 2,
        type: "GENERIC",
        status: "DONE",
        content: 'Created At: x\nCompleted At: y\nCreated the following subagent:\n{"conversationId":"sub-a","logAbsoluteUri":"file:///tmp/a.jsonl"}',
      }),
      jsonText({
        step_index: 3,
        type: "GENERIC",
        status: "DONE",
        content: 'Created At: x\nCompleted At: y\nCreated the following subagent:\n{"conversationId":"sub-b","logAbsoluteUri":"file:///tmp/b.jsonl"}',
      }),
      jsonText({
        step_index: 4,
        type: "SYSTEM_MESSAGE",
        status: "DONE",
        content: "<SYSTEM_MESSAGE>\n[Message] timestamp=t sender=sub-a priority=MESSAGE_PRIORITY_HIGH content=Found it\n</SYSTEM_MESSAGE>",
      }),
    ]
    const spawns = []
    const messages = []
    for (const raw of rawLines) {
      const step = parseTranscriptLine(raw)
      assert.isNotNull(step)
      const res = stepParentTranscript(ps, step)
      ps = res.state
      spawns.push(...res.spawns)
      messages.push(...res.messages)
    }
    assert.deepStrictEqual(
      spawns.map((s) => [s.created.conversationId, s.input.role, s.input.model]),
      [
        ["sub-a", "Reader", "flash_lite"],
        ["sub-b", "Checker", null],
      ],
    )
    assert.deepStrictEqual(messages, [{ sender: "sub-a", content: "Found it" }])
  })

  it("translates a subagent transcript into child items, resolved model, nested subagents, and completion summary", () => {
    const h = new Harness()
    h.out(
      subagentStartedLines({
        parentThreadId: "sess-1",
        threadId: "sub-1",
        input: { role: "File Reader", typeName: "research", prompt: "Read hello.txt", model: "flash_lite", workspace: null },
        itemId: "r1:tool:c1",
      }),
    )
    let st = initialSubagentTranscriptState({
      conversationId: "sub-1",
      threadId: "sub-1",
      parentThreadId: "sess-1",
      parentConversationId: "sess-1",
      itemPrefix: "r1:sub:sub-1",
      model: "flash_lite",
    })
    const steps = [
      { step_index: 0, type: "SYSTEM_MESSAGE", status: "DONE", content: "Prompt" },
      {
        step_index: 1,
        type: "PLANNER_RESPONSE",
        status: "DONE",
        model: "gemini-3.5-flash-lite",
        thinking: "Checking hello.txt.",
        tool_calls: [
          { name: "read_file", args: { Path: '"/w/hello.txt"' } },
          { name: "run_command", args: { CommandLine: '"echo hi"' } },
        ],
      },
      { step_index: 2, type: "GENERIC", status: "DONE", content: "Created At: t1\nCompleted At: t2\n1: hello world" },
      {
        step_index: 3,
        type: "GENERIC",
        status: "DONE",
        exit_code: 0,
        content: "Created At: t1\nCompleted At: t2\nCommand exited with code 0.\n\nCommand output:\nhi\n",
      },
      {
        step_index: 4,
        type: "PLANNER_RESPONSE",
        status: "DONE",
        model: "gemini-3.5-flash-lite",
        tool_calls: [{ name: "send_message", args: { Recipient: '"sess-1"', Message: '"hello world and hi"' } }],
      },
      { step_index: 5, type: "GENERIC", status: "DONE", content: 'Message sent to "sess-1".' },
      { step_index: 6, type: "PLANNER_RESPONSE", status: "DONE", model: "gemini-3.5-flash-lite", content: "hello world and hi" },
    ]
    for (const raw of steps) {
      const parsed = parseTranscriptLine(jsonText(raw))
      assert.isNotNull(parsed)
      const res = stepSubagentTranscript(st, parsed)
      st = res.state
      h.out(res.lines)
    }

    const parent = h.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === "codex-agent-sub-1")
    assert.strictEqual(parent?.title, "File Reader")
    assert.deepStrictEqual(parent?.metadata, { description: "File Reader", prompt: "Read hello.txt" })
    assert.deepStrictEqual(
      {
        status: parent?.subagent?.status,
        model: parent?.subagent?.model,
        agent_type: parent?.subagent?.agent_type,
        summary: parent?.subagent?.summary,
      },
      { status: "completed", model: "gemini-3.5-flash-lite", agent_type: "research", summary: "hello world and hi" },
    )
    const kids = h.items.filter((i) => i.parent_id === "codex-agent-sub-1")
    assert.deepStrictEqual(
      kids.map((i) =>
        i.type === "tool_call"
          ? `${i.type}:${i.name}:${i.kind}:${i.status}`
          : `${i.type}:${i.type === "assistant_message" || i.type === "reasoning" ? i.text : ""}`,
      ),
      [
        "reasoning:Checking hello.txt.",
        "tool_call:Read:read:completed",
        "tool_call:Bash:shell:completed",
        // Exact duplicate trailing content after send_message is suppressed.
        "assistant_message:hello world and hi",
      ],
    )
    const read = kids.find((i): i is ToolCall => i.type === "tool_call" && i.name === "Read")
    assert.deepStrictEqual([read?.path, read?.result?.content], ["/w/hello.txt", "1: hello world"])
    const bash = kids.find((i): i is ToolCall => i.type === "tool_call" && i.name === "Bash")
    assert.deepStrictEqual([bash?.command, bash?.result?.content, bash?.result?.exit_code], ["echo hi", "hi\n", 0])
  })

  it.live("keeps a subagent running across a RUNNING background command and idle wait, then streams later work and final report", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const home = yield* fs.makeTempDirectoryScoped({ prefix: "acp-sub-bg-" })
      const parentDir = `${home}/antigravity-cli/brain/sess-1/.system_generated/logs`
      const childDir = `${home}/antigravity-cli/brain/sub-bg/.system_generated/logs`
      yield* fs.makeDirectory(parentDir, { recursive: true })
      yield* fs.makeDirectory(childDir, { recursive: true })
      const parentLog = `${parentDir}/transcript_full.jsonl`
      const childCompact = `${childDir}/transcript.jsonl`
      const childFull = `${childDir}/transcript_full.jsonl`

      const append = (path: string, steps: ReadonlyArray<unknown>) => fs.writeFileString(path, `${steps.map((s) => jsonText(s)).join("\n")}\n`, { flag: "a" })

      yield* append(parentLog, [
        {
          step_index: 1,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          tool_calls: [{ name: "invoke_subagent", args: { Role: "Checker", TypeName: "self", Prompt: "Run vp check and report." } }],
        },
        {
          step_index: 2,
          type: "GENERIC",
          status: "DONE",
          content: `Created At: t\nCompleted At: t\nCreated the following subagent:\n${jsonText({ conversationId: "sub-bg", logAbsoluteUri: `file://${childCompact}` })}\n`,
        },
      ])

      const h = new Harness()
      const watcher = yield* makeSubagentWatcher({ fs, seed: "r1", sessionId: "sess-1", homes: [home] })
      const reg = yield* watcher.registerSpawn("c1", "r1:sub:c1", {
        role: "Checker",
        typeName: "self",
        prompt: "Run vp check and report.",
        model: null,
        workspace: null,
      })
      assert.strictEqual(reg.conversationId, "sub-bg")
      h.out(
        subagentStartedLines({
          parentThreadId: "sess-1",
          threadId: "sub-bg",
          input: { role: "Checker", typeName: "self", prompt: "Run vp check and report.", model: null, workspace: null },
          itemId: "r1:tool:c1",
        }),
      )

      // Step 81-83: background command starts (GENERIC RUNNING), then subagent goes idle waiting for it.
      yield* append(childFull, [
        { step_index: 0, type: "SYSTEM_MESSAGE", status: "DONE", content: "Run vp check and report." },
        {
          step_index: 81,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          model: "gemini-4-neon-high",
          tool_calls: [{ name: "run_command", args: { CommandLine: "effect-tsgo vp check", WaitMsBeforeAsync: 10000 } }],
        },
        {
          step_index: 82,
          type: "GENERIC",
          status: "RUNNING",
          content: "Created At: t\nTool is running as a background task with task id: sub-bg/task-82\nTask Description: effect-tsgo vp check\n",
        },
        {
          step_index: 83,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          model: "gemini-4-neon-high",
          content: "Waiting for `effect-tsgo vp check` to finish.",
        },
      ])
      // Also write compact file to prove sibling transcript_full.jsonl is preferred.
      yield* append(childCompact, [{ step_index: 0, type: "SYSTEM_MESSAGE", status: "DONE", content: "compact" }])

      const p1 = yield* watcher.poll
      h.out(p1.lines)
      // Must NOT complete early or emit SubagentEnded while waiting on its background task.
      assert.isTrue(yield* watcher.active)
      assert.strictEqual(yield* watcher.pollInterval, "200 millis")
      const mid = h.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === "codex-agent-sub-bg")
      assert.strictEqual(mid?.subagent?.status, "running")
      assert.isUndefined(mid?.subagent?.summary)
      assert.strictEqual(h.effects.filter((e) => e._tag === "SubagentEnded").length, 0)

      // NotificationTimeoutSeconds "still running" ping must not clear the background task either.
      yield* append(childFull, [
        {
          step_index: 84,
          type: "SYSTEM_MESSAGE",
          status: "DONE",
          content:
            '<SYSTEM_MESSAGE>\n[Message] timestamp=t sender=sub-bg/task-82 priority=MESSAGE_PRIORITY_HIGH content=Task id "sub-bg/task-82" is still running.\n</SYSTEM_MESSAGE>',
        },
        { step_index: 85, type: "PLANNER_RESPONSE", status: "DONE", content: "Still waiting." },
      ])
      h.out((yield* watcher.poll).lines)
      assert.strictEqual(h.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === "codex-agent-sub-bg")?.subagent?.status, "running")
      assert.strictEqual(h.effects.filter((e) => e._tag === "SubagentEnded").length, 0)

      // Background task finishes, waking the subagent for more work and its real final report.
      yield* append(childFull, [
        {
          step_index: 86,
          type: "SYSTEM_MESSAGE",
          status: "DONE",
          content:
            '<SYSTEM_MESSAGE>\n[Message] timestamp=t sender=sub-bg/task-82 priority=MESSAGE_PRIORITY_HIGH content=Task id "sub-bg/task-82" finished with result:\nCommand exited with code 0.\n</SYSTEM_MESSAGE>',
        },
        {
          step_index: 87,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          model: "gemini-4-neon-high",
          tool_calls: [{ name: "read_file", args: { Path: "/w/summary.txt" } }],
        },
        { step_index: 88, type: "GENERIC", status: "DONE", content: "Created At: t\nCompleted At: t\n1: all green" },
        {
          step_index: 89,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          model: "gemini-4-neon-high",
          tool_calls: [{ name: "send_message", args: { Recipient: "sess-1", Message: "vp check passed and summary.txt verified." } }],
        },
        { step_index: 90, type: "GENERIC", status: "DONE", content: 'Message sent to "sess-1".' },
        { step_index: 91, type: "PLANNER_RESPONSE", status: "DONE", model: "gemini-4-neon-high", content: "Reported back." },
      ])
      h.out((yield* watcher.poll).lines)

      const done = h.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === "codex-agent-sub-bg")
      assert.strictEqual(done?.subagent?.status, "completed")
      assert.strictEqual(done?.subagent?.summary, "vp check passed and summary.txt verified.")
      assert.strictEqual(h.effects.filter((e) => e._tag === "SubagentEnded").length, 1)
      assert.isTrue(h.items.some((i) => i.parent_id === "codex-agent-sub-bg" && i.type === "tool_call" && i.name === "Read"))

      // Even after completion, watcher keeps a slower poll interval and catches any unexpected later wake-up.
      assert.isFalse(yield* watcher.active)
      assert.strictEqual(yield* watcher.pollInterval, "1 second")
      yield* append(childFull, [
        {
          step_index: 92,
          type: "SYSTEM_MESSAGE",
          status: "DONE",
          content: "<SYSTEM_MESSAGE>\n[Message] timestamp=t sender=timer-1 priority=MESSAGE_PRIORITY_HIGH content=Late wake-up\n</SYSTEM_MESSAGE>",
        },
        {
          step_index: 93,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          tool_calls: [{ name: "send_message", args: { Recipient: "sess-1", Message: "Late follow-up report." } }],
        },
        { step_index: 94, type: "GENERIC", status: "DONE", content: 'Message sent to "sess-1".' },
        { step_index: 95, type: "PLANNER_RESPONSE", status: "DONE", content: "Late follow-up report." },
      ])
      h.out((yield* watcher.poll).lines)
      const afterWake = h.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === "codex-agent-sub-bg")
      assert.strictEqual(afterWake?.subagent?.status, "completed")
      assert.strictEqual(afterWake?.subagent?.summary, "Late follow-up report.")
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  it.live("reads >2 KB reports and prompts cleanly from transcript_full.jsonl, and handles truncated compact transcript.jsonl fallback", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const home = yield* fs.makeTempDirectoryScoped({ prefix: "acp-sub-long-" })
      const longPromptA = `Audit module A:\n${"A".repeat(2600)}\nEnd A.`
      const longPromptB = `Audit module B:\n${"B".repeat(2600)}\nEnd B.`
      const longReport = `Wave 1B complete (HE-166).\n\n### LOC Summary\n${"- item line\n".repeat(220)}Final total: 1234 LOC.`
      assert.isAbove(longPromptA.length, 2500)
      assert.isAbove(longReport.length, 2500)

      // 1) Full transcript present: sibling transcript_full.jsonl is read untruncated with already-decoded args.
      const parentDir = `${home}/antigravity-cli/brain/sess-full/.system_generated/logs`
      const childADir = `${home}/antigravity-cli/brain/sub-a/.system_generated/logs`
      const childBDir = `${home}/antigravity-cli/brain/sub-b/.system_generated/logs`
      const nestedDir = `${home}/antigravity-cli/brain/sub-nested/.system_generated/logs`
      for (const d of [parentDir, childADir, childBDir, nestedDir]) yield* fs.makeDirectory(d, { recursive: true })

      const writeJsonl = (path: string, steps: ReadonlyArray<unknown>) => fs.writeFileString(path, `${steps.map((s) => jsonText(s)).join("\n")}\n`)

      yield* writeJsonl(`${parentDir}/transcript_full.jsonl`, [
        {
          step_index: 1,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          tool_calls: [
            { name: "invoke_subagent", args: { Role: "Auditor", TypeName: "research", Prompt: longPromptA } },
            { name: "invoke_subagent", args: { Role: "Auditor", TypeName: "research", Prompt: longPromptB } },
          ],
        },
        {
          step_index: 2,
          type: "GENERIC",
          status: "DONE",
          content: `Created the following subagent:\n${jsonText({ conversationId: "sub-a", logAbsoluteUri: `file://${childADir}/transcript.jsonl` })}\n`,
        },
        {
          step_index: 3,
          type: "GENERIC",
          status: "DONE",
          content: `Created the following subagent:\n${jsonText({ conversationId: "sub-b", logAbsoluteUri: `file://${childBDir}/transcript.jsonl` })}\n`,
        },
      ])
      // Compact transcript_full.jsonl sibling for sub-a has >2 KB report and a >2 KB nested subagent prompt.
      yield* writeJsonl(`${childADir}/transcript.jsonl`, [
        { step_index: 0, type: "SYSTEM_MESSAGE", status: "DONE", content: "truncated" },
        {
          step_index: 1,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          tool_calls: [
            {
              name: "send_message",
              args: { Recipient: '"sess-full"', Message: `"${longReport.slice(0, 120).replaceAll("\n", "\\n")}\n<truncated 2500 bytes>` },
            },
          ],
          truncated_fields: ["tool_calls"],
        },
      ])
      yield* writeJsonl(`${childADir}/transcript_full.jsonl`, [
        { step_index: 0, type: "SYSTEM_MESSAGE", status: "DONE", content: longPromptA },
        {
          step_index: 1,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          model: "gemini-3.5-flash",
          tool_calls: [{ name: "invoke_subagent", args: { Role: "Deep Dive", TypeName: "research", Prompt: longPromptB } }],
        },
        {
          step_index: 2,
          type: "GENERIC",
          status: "DONE",
          content: `Created the following subagent:\n${jsonText({ conversationId: "sub-nested", logAbsoluteUri: `file://${nestedDir}/transcript.jsonl` })}\n`,
        },
        {
          step_index: 3,
          type: "SYSTEM_MESSAGE",
          status: "DONE",
          content: "<SYSTEM_MESSAGE>\n[Message] timestamp=t sender=sub-nested priority=MESSAGE_PRIORITY_HIGH content=Nested ok\n</SYSTEM_MESSAGE>",
        },
        {
          step_index: 4,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          model: "gemini-3.5-flash",
          tool_calls: [{ name: "send_message", args: { Recipient: "sess-full", Message: longReport } }],
        },
        { step_index: 5, type: "GENERIC", status: "DONE", content: 'Message sent to "sess-full".' },
        { step_index: 6, type: "PLANNER_RESPONSE", status: "DONE", model: "gemini-3.5-flash", content: "Done." },
      ])

      const watcherFull = yield* makeSubagentWatcher({ fs, seed: "r1", sessionId: "sess-full", homes: [home] })
      // Register B BEFORE A (out-of-order completion of parallel spawns with identical Role "Auditor"): must match by prompt, not swap!
      const regB = yield* watcherFull.registerSpawn("call_b", "r1:sub:call_b", {
        role: "Auditor",
        typeName: "research",
        prompt: longPromptB,
        model: null,
        workspace: null,
      })
      const regA = yield* watcherFull.registerSpawn("call_a", "r1:sub:call_a", {
        role: "Auditor",
        typeName: "research",
        prompt: longPromptA,
        model: null,
        workspace: null,
      })
      assert.strictEqual(regB.conversationId, "sub-b")
      assert.strictEqual(regA.conversationId, "sub-a")

      const h = new Harness()
      h.out(
        subagentStartedLines({
          parentThreadId: "sess-full",
          threadId: "sub-a",
          input: { role: "Auditor", typeName: "research", prompt: longPromptA, model: null, workspace: null },
          itemId: "r1:tool:call_a",
        }),
      )
      h.out((yield* watcherFull.poll).lines)

      const subA = h.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === "codex-agent-sub-a")
      assert.strictEqual(subA?.subagent?.status, "completed")
      assert.strictEqual(subA?.subagent?.summary, longReport)
      const reply = h.items.find((i) => i.parent_id === "codex-agent-sub-a" && i.type === "assistant_message")
      assert.strictEqual(reply?.type === "assistant_message" ? reply.text : null, longReport)
      const nested = h.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === "codex-agent-sub-nested")
      assert.strictEqual(nested?.metadata?.["prompt"], longPromptB)

      // 2) Compact-only fallback (no transcript_full.jsonl): truncated >2 KB prompt still matches by prefix and truncated >2 KB report unescapes cleanly.
      const compactParentDir = `${home}/antigravity-cli/brain/sess-compact/.system_generated/logs`
      const compactChildDir = `${home}/antigravity-cli/brain/sub-compact-b/.system_generated/logs`
      yield* fs.makeDirectory(compactParentDir, { recursive: true })
      yield* fs.makeDirectory(compactChildDir, { recursive: true })
      yield* writeJsonl(`${compactParentDir}/transcript.jsonl`, [
        {
          step_index: 1,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          tool_calls: [
            { name: "invoke_subagent", args: { Role: '"Auditor"', TypeName: '"research"', Prompt: truncJson(longPromptA, 1800) } },
            { name: "invoke_subagent", args: { Role: '"Auditor"', TypeName: '"research"', Prompt: truncJson(longPromptB, 1800) } },
          ],
          truncated_fields: ["tool_calls"],
        },
        {
          step_index: 2,
          type: "GENERIC",
          status: "DONE",
          content: `Created the following subagent:\n${jsonText({ conversationId: "sub-compact-a" })}\n`,
        },
        {
          step_index: 3,
          type: "GENERIC",
          status: "DONE",
          content: `Created the following subagent:\n${jsonText({ conversationId: "sub-compact-b", logAbsoluteUri: `file://${compactChildDir}/transcript.jsonl` })}\n`,
        },
      ])
      yield* writeJsonl(`${compactChildDir}/transcript.jsonl`, [
        { step_index: 0, type: "SYSTEM_MESSAGE", status: "DONE", content: "prompt" },
        {
          step_index: 1,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          tool_calls: [{ name: "send_message", args: { Recipient: '"sess-compact"', Message: truncJson(longReport, 1800) } }],
          truncated_fields: ["tool_calls"],
        },
        { step_index: 2, type: "GENERIC", status: "DONE", content: 'Message sent to "sess-compact".' },
        { step_index: 3, type: "PLANNER_RESPONSE", status: "DONE", content: "Done." },
      ])

      const watcherCompact = yield* makeSubagentWatcher({ fs, seed: "r2", sessionId: "sess-compact", homes: [home] })
      // Register B before A again: prefix match on truncated prompt must match sub-compact-b, not swap to sub-compact-a!
      const compactB = yield* watcherCompact.registerSpawn("cb", "r2:sub:cb", {
        role: "Auditor",
        typeName: "research",
        prompt: longPromptB,
        model: null,
        workspace: null,
      })
      assert.strictEqual(compactB.conversationId, "sub-compact-b")

      const hc = new Harness()
      hc.out(
        subagentStartedLines({
          parentThreadId: "sess-compact",
          threadId: "sub-compact-b",
          input: { role: "Auditor", typeName: "research", prompt: longPromptB, model: null, workspace: null },
          itemId: "r2:tool:cb",
        }),
      )
      hc.out((yield* watcherCompact.poll).lines)
      const subCompact = hc.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === "codex-agent-sub-compact-b")
      const summary = subCompact?.subagent?.summary ?? ""
      assert.isTrue(summary.startsWith("Wave 1B complete (HE-166).\n\n### LOC Summary\n"))
      assert.isFalse(summary.startsWith('"'))
      assert.notInclude(summary, "\\n")
      assert.match(summary, /\n<truncated \d+ bytes>$/u)
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  it("maps update_steps in a subagent transcript to a child TodoWrite plan updated in place", () => {
    const h = new Harness()
    const input = { role: "Planner", typeName: "self", prompt: "Plan and execute", model: null, workspace: null }
    h.out(subagentStartedLines({ parentThreadId: "sess-1", threadId: "sub-plan", input, itemId: "r1:tool:c1" }))
    let state = initialSubagentTranscriptState({
      conversationId: "sub-plan",
      threadId: "sub-plan",
      parentThreadId: "sess-1",
      parentConversationId: "sess-1",
      itemPrefix: "r1:sub:sub-plan",
      model: null,
    })

    const feed = (step: Parameters<typeof stepSubagentTranscript>[1]) => {
      const res = stepSubagentTranscript(state, step, true)
      state = res.state
      h.out(res.lines)
    }

    feed({ step_index: 0, type: "SYSTEM_MESSAGE", status: "DONE", content: "prompt" })
    feed({
      step_index: 1,
      type: "PLANNER_RESPONSE",
      status: "DONE",
      tool_calls: [
        {
          name: "update_steps",
          args: {
            steps: [
              { title: "Inspect module", status: "in_progress" },
              { title: "Edit file", status: "pending" },
            ],
          },
        },
      ],
    })
    feed({ step_index: 2, type: "GENERIC", status: "DONE", content: "OK" })
    feed({
      step_index: 3,
      type: "PLANNER_RESPONSE",
      status: "DONE",
      tool_calls: [
        {
          name: "update_steps",
          args: {
            steps: [
              { title: "Inspect module", status: "done" },
              { title: "Edit file", status: "skipped" },
            ],
          },
        },
      ],
    })
    feed({ step_index: 4, type: "GENERIC", status: "DONE", content: "OK" })

    const childTodos = h.items.filter((i): i is ToolCall => i.type === "tool_call" && i.parent_id === "codex-agent-sub-plan" && i.kind === "todo")
    assert.strictEqual(childTodos.length, 1)
    assert.deepStrictEqual(childTodos[0]?.todos, [
      { text: "Inspect module", status: "completed" },
      { text: "Edit file", status: "completed" },
    ])
    // No fallback generic `acp` tool call is emitted for `update_steps`.
    assert.strictEqual(h.items.filter((i) => i.type === "tool_call" && i.name === "update_steps").length, 0)
  })

  it.live("reconciles late-linking parallel subagents without losing or swapping them (HE-170)", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const home = yield* fs.makeTempDirectoryScoped({ prefix: "acp-sub-reconcile-" })
      const writeJsonl = (path: string, steps: ReadonlyArray<unknown>) => fs.writeFileString(path, `${steps.map((s) => jsonText(s)).join("\n")}\n`)

      // Case 1 (Lost): A completes before its transcript step is on disk; B completes when both A and B are on disk.
      const parent1Dir = `${home}/antigravity-cli/brain/sess-lost/.system_generated/logs`
      const childADir = `${home}/antigravity-cli/brain/sub-lost-a/.system_generated/logs`
      const childBDir = `${home}/antigravity-cli/brain/sub-lost-b/.system_generated/logs`
      yield* fs.makeDirectory(parent1Dir, { recursive: true })
      yield* fs.makeDirectory(childADir, { recursive: true })
      yield* fs.makeDirectory(childBDir, { recursive: true })

      const watcher1 = yield* makeSubagentWatcher({ fs, seed: "r1", sessionId: "sess-lost", homes: [home] })
      const inputA = { role: "Alpha", typeName: "research", prompt: "Inspect module A", model: null, workspace: null }
      const inputB = { role: "Beta", typeName: "research", prompt: "Inspect module B", model: null, workspace: null }

      // A's invoke_subagent finishes before the parent transcript file exists.
      const regA = yield* watcher1.registerSpawn("ca", "r1:sub:ca", inputA)
      assert.deepStrictEqual(regA, { threadId: "r1:sub:ca", conversationId: null, linked: false, others: [] })

      // Now both A and B appear on disk, along with their child transcripts.
      yield* writeJsonl(`${parent1Dir}/transcript_full.jsonl`, [
        {
          step_index: 1,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          tool_calls: [
            { name: "invoke_subagent", args: { Role: "Alpha", TypeName: "research", Prompt: "Inspect module A" } },
            { name: "invoke_subagent", args: { Role: "Beta", TypeName: "research", Prompt: "Inspect module B" } },
          ],
        },
        {
          step_index: 2,
          type: "GENERIC",
          status: "DONE",
          content: `Created the following subagent:\n${jsonText({ conversationId: "sub-lost-a", logAbsoluteUri: `file://${childADir}/transcript.jsonl` })}\n`,
        },
        {
          step_index: 3,
          type: "GENERIC",
          status: "DONE",
          content: `Created the following subagent:\n${jsonText({ conversationId: "sub-lost-b", logAbsoluteUri: `file://${childBDir}/transcript.jsonl` })}\n`,
        },
      ])
      yield* writeJsonl(`${childADir}/transcript_full.jsonl`, [
        { step_index: 0, type: "SYSTEM_MESSAGE", status: "DONE", content: "Inspect module A" },
        {
          step_index: 1,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          tool_calls: [{ name: "send_message", args: { Recipient: "sess-lost", Message: "Report from Alpha." } }],
        },
        { step_index: 2, type: "GENERIC", status: "DONE", content: 'Message sent to "sess-lost".' },
        { step_index: 3, type: "PLANNER_RESPONSE", status: "DONE", content: "Done." },
      ])
      yield* writeJsonl(`${childBDir}/transcript_full.jsonl`, [
        { step_index: 0, type: "SYSTEM_MESSAGE", status: "DONE", content: "Inspect module B" },
        {
          step_index: 1,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          tool_calls: [{ name: "send_message", args: { Recipient: "sess-lost", Message: "Report from Beta." } }],
        },
        { step_index: 2, type: "GENERIC", status: "DONE", content: 'Message sent to "sess-lost".' },
        { step_index: 3, type: "PLANNER_RESPONSE", status: "DONE", content: "Done." },
      ])

      // B registers and reconciles A as well so A is never left stranded in unlinkedCalls/unclaimedSpawns.
      const regB = yield* watcher1.registerSpawn("cb", "r1:sub:cb", inputB)
      assert.deepStrictEqual(regB, {
        threadId: "sub-lost-b",
        conversationId: "sub-lost-b",
        linked: true,
        others: [{ toolCallId: "ca", conversationId: "sub-lost-a" }],
      })

      const h1 = new Harness()
      h1.out(subagentStartedLines({ parentThreadId: "sess-lost", threadId: "r1:sub:ca", input: inputA, itemId: "r1:tool:ca" }))
      h1.out(subagentStartedLines({ parentThreadId: "sess-lost", threadId: "sub-lost-b", input: inputB, itemId: "r1:tool:cb" }))
      const polled1 = yield* watcher1.poll
      h1.out(polled1.lines)
      const cardA = h1.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === "codex-agent-r1:sub:ca")
      const cardB = h1.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === "codex-agent-sub-lost-b")
      assert.strictEqual(cardA?.subagent?.summary, "Report from Alpha.")
      assert.strictEqual(cardB?.subagent?.summary, "Report from Beta.")
      assert.isFalse(yield* watcher1.active)
      assert.strictEqual(yield* watcher1.pollInterval, "1 second")

      // Case 2 (Swapped): B completes when only A's spawn is on disk; B must NOT steal A's conversationId.
      const parent2Dir = `${home}/antigravity-cli/brain/sess-swap/.system_generated/logs`
      const swapADir = `${home}/antigravity-cli/brain/sub-swap-a/.system_generated/logs`
      const swapBDir = `${home}/antigravity-cli/brain/sub-swap-b/.system_generated/logs`
      yield* fs.makeDirectory(parent2Dir, { recursive: true })
      yield* fs.makeDirectory(swapADir, { recursive: true })
      yield* fs.makeDirectory(swapBDir, { recursive: true })

      const parent2Log = `${parent2Dir}/transcript_full.jsonl`
      const step1 = {
        step_index: 1,
        type: "PLANNER_RESPONSE",
        status: "DONE",
        tool_calls: [
          { name: "invoke_subagent", args: { Role: "Alpha", TypeName: "research", Prompt: "Inspect module A" } },
          { name: "invoke_subagent", args: { Role: "Beta", TypeName: "research", Prompt: "Inspect module B" } },
        ],
      }
      const step2 = {
        step_index: 2,
        type: "GENERIC",
        status: "DONE",
        content: `Created the following subagent:\n${jsonText({ conversationId: "sub-swap-a", logAbsoluteUri: `file://${swapADir}/transcript.jsonl` })}\n`,
      }
      const step3 = {
        step_index: 3,
        type: "GENERIC",
        status: "DONE",
        content: `Created the following subagent:\n${jsonText({ conversationId: "sub-swap-b", logAbsoluteUri: `file://${swapBDir}/transcript.jsonl` })}\n`,
      }
      yield* writeJsonl(parent2Log, [step1, step2])
      yield* writeJsonl(`${swapADir}/transcript_full.jsonl`, [
        { step_index: 0, type: "SYSTEM_MESSAGE", status: "DONE", content: "Inspect module A" },
        {
          step_index: 1,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          tool_calls: [{ name: "send_message", args: { Recipient: "sess-swap", Message: "Only Alpha" } }],
        },
        { step_index: 2, type: "GENERIC", status: "DONE", content: 'Message sent to "sess-swap".' },
        { step_index: 3, type: "PLANNER_RESPONSE", status: "DONE", content: "Done." },
      ])
      yield* writeJsonl(`${swapBDir}/transcript_full.jsonl`, [
        { step_index: 0, type: "SYSTEM_MESSAGE", status: "DONE", content: "Inspect module B" },
        {
          step_index: 1,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          tool_calls: [{ name: "send_message", args: { Recipient: "sess-swap", Message: "Only Beta" } }],
        },
        { step_index: 2, type: "GENERIC", status: "DONE", content: 'Message sent to "sess-swap".' },
        { step_index: 3, type: "PLANNER_RESPONSE", status: "DONE", content: "Done." },
      ])

      const watcher2 = yield* makeSubagentWatcher({ fs, seed: "r2", sessionId: "sess-swap", homes: [home] })
      // B registers first while only A's spawn is on disk: must stay unlinked rather than grabbing sub-swap-a.
      const swapRegB = yield* watcher2.registerSpawn("cb", "r2:sub:cb", inputB)
      assert.deepStrictEqual(swapRegB, { threadId: "r2:sub:cb", conversationId: null, linked: false, others: [] })
      // A registers next and gets its own sub-swap-a.
      const swapRegA = yield* watcher2.registerSpawn("ca", "r2:sub:ca", inputA)
      assert.deepStrictEqual(swapRegA, { threadId: "sub-swap-a", conversationId: "sub-swap-a", linked: true, others: [] })
      // Now B's spawn is flushed to disk; poll reconciles B with sub-swap-b.
      yield* writeJsonl(parent2Log, [step1, step2, step3])
      const h2 = new Harness()
      h2.out(subagentStartedLines({ parentThreadId: "sess-swap", threadId: "r2:sub:cb", input: inputB, itemId: "r2:tool:cb" }))
      h2.out(subagentStartedLines({ parentThreadId: "sess-swap", threadId: "sub-swap-a", input: inputA, itemId: "r2:tool:ca" }))
      const polled2 = yield* watcher2.poll
      assert.deepStrictEqual(polled2.linked, [{ toolCallId: "cb", conversationId: "sub-swap-b" }])
      h2.out(polled2.lines)
      const swapCardA = h2.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === "codex-agent-sub-swap-a")
      const swapCardB = h2.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === "codex-agent-r2:sub:cb")
      assert.strictEqual(swapCardA?.subagent?.summary, "Only Alpha")
      assert.strictEqual(swapCardB?.subagent?.summary, "Only Beta")

      // Fallback still links when neither role nor prompt can be compared.
      const parent3Dir = `${home}/antigravity-cli/brain/sess-anon/.system_generated/logs`
      yield* fs.makeDirectory(parent3Dir, { recursive: true })
      yield* writeJsonl(`${parent3Dir}/transcript_full.jsonl`, [
        { step_index: 1, type: "PLANNER_RESPONSE", status: "DONE", tool_calls: [{ name: "invoke_subagent", args: {} }] },
        { step_index: 2, type: "GENERIC", status: "DONE", content: `Created the following subagent:\n${jsonText({ conversationId: "sub-anon-1" })}\n` },
      ])
      const watcher3 = yield* makeSubagentWatcher({ fs, seed: "r3", sessionId: "sess-anon", homes: [home] })
      const anonReg = yield* watcher3.registerSpawn("c1", "r3:sub:c1", { role: null, typeName: "self", prompt: null, model: null, workspace: null })
      assert.deepStrictEqual(anonReg, { threadId: "sub-anon-1", conversationId: "sub-anon-1", linked: true, others: [] })
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  it.live("manage_subagents kill_all and kill emit thread/closed for nested and resumed-session subagents (HE-170)", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const home = yield* fs.makeTempDirectoryScoped({ prefix: "acp-sub-kill-" })
      const writeJsonl = (path: string, steps: ReadonlyArray<unknown>) => fs.writeFileString(path, `${steps.map((s) => jsonText(s)).join("\n")}\n`)

      // Case 1 (Nested): main starts A (running) and Done (completed); A starts nested B (running).
      // Main calls kill_all: both A and nested B get thread/closed, while Done stays completed.
      const parentDir = `${home}/antigravity-cli/brain/sess-1/.system_generated/logs`
      const childADir = `${home}/antigravity-cli/brain/sub-a/.system_generated/logs`
      const childBDir = `${home}/antigravity-cli/brain/sub-b/.system_generated/logs`
      const childDoneDir = `${home}/antigravity-cli/brain/sub-done/.system_generated/logs`
      yield* fs.makeDirectory(parentDir, { recursive: true })
      yield* fs.makeDirectory(childADir, { recursive: true })
      yield* fs.makeDirectory(childBDir, { recursive: true })
      yield* fs.makeDirectory(childDoneDir, { recursive: true })

      yield* writeJsonl(`${parentDir}/transcript_full.jsonl`, [
        {
          step_index: 1,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          tool_calls: [
            { name: "invoke_subagent", args: { Role: "Lead", TypeName: "self", Prompt: "Start nested" } },
            { name: "invoke_subagent", args: { Role: "Quick", TypeName: "research", Prompt: "Finish fast" } },
          ],
        },
        {
          step_index: 2,
          type: "GENERIC",
          status: "DONE",
          content: `Created the following subagent:\n${jsonText({ conversationId: "sub-a", logAbsoluteUri: `file://${childADir}/transcript.jsonl` })}\n`,
        },
        {
          step_index: 3,
          type: "GENERIC",
          status: "DONE",
          content: `Created the following subagent:\n${jsonText({ conversationId: "sub-done", logAbsoluteUri: `file://${childDoneDir}/transcript.jsonl` })}\n`,
        },
      ])
      yield* writeJsonl(`${childADir}/transcript_full.jsonl`, [
        { step_index: 0, type: "SYSTEM_MESSAGE", status: "DONE", content: "Start nested" },
        {
          step_index: 1,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          tool_calls: [{ name: "invoke_subagent", args: { Role: "Nested Worker", TypeName: "research", Prompt: "Do nested work" } }],
        },
        {
          step_index: 2,
          type: "GENERIC",
          status: "DONE",
          content: `Created the following subagent:\n${jsonText({ conversationId: "sub-b", logAbsoluteUri: `file://${childBDir}/transcript.jsonl` })}\n`,
        },
      ])
      yield* writeJsonl(`${childBDir}/transcript_full.jsonl`, [{ step_index: 0, type: "SYSTEM_MESSAGE", status: "DONE", content: "Do nested work" }])
      yield* writeJsonl(`${childDoneDir}/transcript_full.jsonl`, [
        { step_index: 0, type: "SYSTEM_MESSAGE", status: "DONE", content: "Finish fast" },
        { step_index: 1, type: "PLANNER_RESPONSE", status: "DONE", content: "All done." },
      ])

      const h1 = new Harness()
      h1.turn()
      const watcher1 = yield* makeSubagentWatcher({ fs, seed: "r1", sessionId: "sess-1", homes: [home] })
      const regA = yield* watcher1.registerSpawn("ca", "r1:sub:ca", { role: "Lead", typeName: "self", prompt: "Start nested", model: null, workspace: null })
      h1.acp({
        sessionUpdate: "tool_call_update",
        toolCallId: "ca",
        name: "invoke_subagent",
        kind: "other",
        status: "completed",
        rawInput: { Role: "Lead", TypeName: "self", Prompt: "Start nested" },
        rawOutput: { conversationId: regA.conversationId },
      })
      h1.state = markSubagentWatched(h1.state, "ca", regA.conversationId ?? "")
      const regDone = yield* watcher1.registerSpawn("cd", "r1:sub:cd", {
        role: "Quick",
        typeName: "research",
        prompt: "Finish fast",
        model: null,
        workspace: null,
      })
      h1.acp({
        sessionUpdate: "tool_call_update",
        toolCallId: "cd",
        name: "invoke_subagent",
        kind: "other",
        status: "completed",
        rawInput: { Role: "Quick", TypeName: "research", Prompt: "Finish fast" },
        rawOutput: { conversationId: regDone.conversationId },
      })
      h1.state = markSubagentWatched(h1.state, "cd", regDone.conversationId ?? "")
      h1.out((yield* watcher1.poll).lines)

      const subStatus = (h: Harness, id: string) => h.items.find((i): i is ToolCall => i.type === "tool_call" && i.id === `codex-agent-${id}`)?.subagent?.status
      assert.strictEqual(subStatus(h1, "sub-a"), "running")
      assert.strictEqual(subStatus(h1, "sub-b"), "running")
      assert.strictEqual(subStatus(h1, "sub-done"), "completed")

      // Main agent runs manage_subagents kill_all: both watched running subagents (direct A and nested B) are closed;
      // the already-completed subagent stays completed.
      h1.acp({
        sessionUpdate: "tool_call_update",
        toolCallId: "mk1",
        name: "manage_subagents",
        kind: "other",
        status: "completed",
        rawInput: { Action: "kill_all" },
      })
      const closed1 = yield* watcher1.markKilled("all")
      assert.deepStrictEqual(closed1, [subagentClosedLine("sub-a"), subagentClosedLine("sub-b")])
      h1.out(closed1)
      assert.strictEqual(subStatus(h1, "sub-a"), "stopped")
      assert.strictEqual(subStatus(h1, "sub-b"), "stopped")
      assert.strictEqual(subStatus(h1, "sub-done"), "completed")

      // Explicit `kill` on a parent also stops its running nested descendants.
      const watcherNestedKill = yield* makeSubagentWatcher({ fs, seed: "r1b", sessionId: "sess-1", homes: [home] })
      yield* watcherNestedKill.registerSpawn("ca", "r1b:sub:ca", { role: "Lead", typeName: "self", prompt: "Start nested", model: null, workspace: null })
      yield* watcherNestedKill.poll
      const closedSubtree = yield* watcherNestedKill.markKilled(["sub-a"])
      assert.deepStrictEqual(closedSubtree, [subagentClosedLine("sub-a"), subagentClosedLine("sub-b")])

      // Case 2 (Resumed session): an earlier run's subagent is seeded as completed, woken via send_message,
      // then killed by main's manage_subagents kill_all -> thread/closed is emitted and it settles to stopped.
      const resumedParentDir = `${home}/antigravity-cli/brain/sess-resumed/.system_generated/logs`
      const oldSubDir = `${home}/antigravity-cli/brain/old-sub-1/.system_generated/logs`
      yield* fs.makeDirectory(resumedParentDir, { recursive: true })
      yield* fs.makeDirectory(oldSubDir, { recursive: true })
      const oldSubLog = `${oldSubDir}/transcript_full.jsonl`
      yield* writeJsonl(`${resumedParentDir}/transcript_full.jsonl`, [
        {
          step_index: 1,
          type: "PLANNER_RESPONSE",
          status: "DONE",
          tool_calls: [{ name: "invoke_subagent", args: { Role: "Old Worker", TypeName: "research", Prompt: "Old job" } }],
        },
        {
          step_index: 2,
          type: "GENERIC",
          status: "DONE",
          content: `Created the following subagent:\n${jsonText({ conversationId: "old-sub-1", logAbsoluteUri: `file://${oldSubDir}/transcript.jsonl` })}\n`,
        },
      ])
      const oldSteps: Array<unknown> = [
        { step_index: 0, type: "SYSTEM_MESSAGE", status: "DONE", content: "Old job" },
        { step_index: 1, type: "PLANNER_RESPONSE", status: "DONE", content: "First run done." },
      ]
      yield* writeJsonl(oldSubLog, oldSteps)

      const watcher2 = yield* makeSubagentWatcher({ fs, seed: "r2", sessionId: "sess-resumed", homes: [home] })
      yield* watcher2.seedExisting

      // The board already has the card for old-sub-1 from the earlier run.
      const h2 = new Harness()
      h2.state = initialState("r2", "sess-resumed")
      h2.turn()
      h2.out(
        subagentStartedLines({
          parentThreadId: "sess-resumed",
          threadId: "old-sub-1",
          input: { role: "Old Worker", typeName: "research", prompt: "Old job", model: null, workspace: null },
          itemId: "r1:tool:old",
        }),
      )
      // Main sends a message waking old-sub-1; its transcript records the incoming SYSTEM_MESSAGE so watcher emits running.
      yield* watcher2.wake("old-sub-1")
      oldSteps.push({
        step_index: 2,
        type: "SYSTEM_MESSAGE",
        status: "DONE",
        content: "[Message] sender=sess-resumed content=Please check one more thing.",
      })
      yield* writeJsonl(oldSubLog, oldSteps)
      h2.out((yield* watcher2.poll).lines)
      assert.strictEqual(subStatus(h2, "old-sub-1"), "running")

      // Main calls kill_all: old-sub-1 isn't in map.ts's state.subagents (it came from an earlier run),
      // so markKilled("all") must return thread/closed for it.
      h2.acp({
        sessionUpdate: "tool_call_update",
        toolCallId: "mk2",
        name: "manage_subagents",
        kind: "other",
        status: "completed",
        rawInput: { Action: "kill_all" },
      })
      const closed2 = yield* watcher2.markKilled("all")
      assert.deepStrictEqual(closed2, [subagentClosedLine("old-sub-1")])
      h2.out(closed2)
      assert.strictEqual(subStatus(h2, "old-sub-1"), "stopped")
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )
})
