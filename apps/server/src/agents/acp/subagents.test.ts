import { assert, describe, it } from "@effect/vitest"
import { applyEvents, initialState as threadState, TaskId, Timestamp } from "@huntaway/contracts"
import type { Item, SavedEvent, Snapshot, ToolCall } from "@huntaway/contracts"
import { Option, Result } from "effect"
import { jsonText } from "../claude/tools.ts"
import { decodeLine } from "../codex/lines.ts"
import type { CodexLine } from "../codex/lines.ts"
import { classify } from "../codex/requests.ts"
import { emptyState, numbered, translate } from "../codex/translate.ts"
import type { CodexState } from "../codex/translate.ts"
import { answerPermission, askPermission, endTurn, initialState, markSubagentWatched, startTurn, threadStarted, update } from "./map.ts"
import type { AcpState, Line, Pending } from "./map.ts"
import { decodePermission, sessionUpdate } from "./protocol.ts"
import {
  decodeTranscriptArgs,
  fileUriToPath,
  initialParentTranscriptState,
  initialSubagentTranscriptState,
  parseCreatedSubagent,
  parseIncomingMessage,
  parseTranscriptLine,
  siblingTranscriptPath,
  stepParentTranscript,
  stepSubagentTranscript,
  subagentStartedLines,
  transcriptPaths,
} from "./subagents.ts"

const at = Timestamp.make("2026-12-13T03:45:00.000Z")

class Harness {
  state: AcpState = initialState("r1", "sess-1")
  codex: CodexState = emptyState
  snapshot: Snapshot = threadState({ id: TaskId.make("t"), harness: "codex", status: "running", created_at: at })
  session: string | null = null
  writeNo = 0
  readonly lines: Array<CodexLine> = []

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
      "/home/u/.gemini/antigravity-cli/brain/sess-1/.system_generated/logs/transcript.jsonl",
      "/home/u/.gemini/antigravity-acp/brain/sess-1/.system_generated/logs/transcript.jsonl",
    ])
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
})
