import { describe, expect, it } from "@effect/vitest"
import { askerName } from "@huntaway/client"
import {
  applyEvent,
  initialState,
  type Item,
  itemPage,
  type Snapshot,
  snapshotWindow,
  TaskId,
  Timestamp,
  type ThreadRequest,
  withPage,
} from "@huntaway/contracts"
import { buildItemModel, keyOf, toolName } from "../../src/components/task/thread/itemModel"

// The old tests/itemModel.test.ts, on items made here rather than by the old server's translator from messages.
// Dropped: "a thread's items draw what its messages did" (and its forked Skill and "at every point" cases), which
// compared the view with what the view on messages drew (fixtures/threadHistoryDrawn.json) through the old
// translator; the new translator's own tests (apps/server, 2.4) hold what items a session makes.

const T = TaskId.make("t")
const at = (s: number) => Timestamp.make(`2026-10-26T07:${String(Math.floor(s / 60)).padStart(2, "0")}:${String(s % 60).padStart(2, "0")}.000Z`)

const text = (n: number, body: string, parent_id?: string): Item => ({
  id: `legacy:${n}:0`,
  type: "assistant_message",
  text: body,
  ...(parent_id === undefined ? {} : { parent_id }),
})

const subagent = (id: string, description: string, prompt: string, background: boolean): Item => ({
  id,
  type: "tool_call",
  name: "Agent",
  kind: "subagent",
  input: { description, prompt, ...(background ? { run_in_background: true } : {}) },
  status: "completed",
  result: { content: background ? "Async agent launched successfully" : "Found it" },
  subagent: { status: "completed", ...(background ? { background: true, summary: "Back" } : { tool_uses: 2 }) },
})

const whole = (items: ReadonlyArray<Item>, requests: ReadonlyArray<ThreadRequest> = []): Snapshot => ({
  ...initialState({ id: T, harness: "claude", status: "idle", created_at: at(0) }),
  items,
  requests,
})

/** A command's prompt as the board stores a Codex-shaped request (an ACP agent's has `agent: "acp"` too). */
const codexPrompt = (id: string, metadata: Record<string, unknown>): ThreadRequest => ({
  id,
  type: "permission",
  name: "Bash",
  kind: "shell",
  input: { command: "ls" },
  created_at: at(1),
  metadata: { request_id: id, status: "pending", tool_name: "Bash", codex: { id: 1, method: "item/commandExecution/requestApproval" }, ...metadata },
})

/** A finished tool call, of an MCP server when `server` is given. */
const call = (id: string, name: string, server?: string): Item => ({
  id,
  type: "tool_call",
  name,
  kind: server === undefined ? "other" : "mcp",
  ...(server === undefined ? {} : { server }),
  input: {},
  status: "completed",
  result: { content: "ok" },
})

describe("buildItemModel", () => {
  it("keys and tool names come back as the messages had them", () => {
    expect([keyOf("legacy:12"), keyOf("legacy:12:3"), keyOf("legacy:12:result"), keyOf("toolu_1")]).toEqual(["12", "12.3", "12.result", "toolu_1"])
    expect(toolName({ name: "pr_view", kind: "mcp", server: "gh" })).toBe("mcp__gh__pr_view")
    expect(toolName({ name: "board", kind: "app" })).toBe("mcp__app__board")
    expect(toolName({ name: "Bash", kind: "shell" })).toBe("Bash")
  })

  it("an html_render call is a page of its own between the tool groups around it (HE-78)", () => {
    const model = buildItemModel(
      whole([call("a", "Read"), call("b", "html_preview", "huntaway"), call("c", "html_render", "huntaway"), call("d", "Bash"), call("e", "Bash")]),
      false,
    )
    expect(model.items.map((row) => (row.type === "tools" ? `tools:${row.calls.map((c) => c.id).join("")}` : `${row.type}:${row.key}`))).toEqual([
      "tools:ab",
      "html:c",
      "tools:de",
    ])
  })

  it("generate_image and edit_image calls on the images server are images of their own; another server's aren't (HE-148, HE-153)", () => {
    const model = buildItemModel(
      whole([
        call("a", "list_images", "images"),
        call("b", "generate_image", "images"),
        call("c", "edit_image", "images"),
        call("d", "generate_image", "mine"),
        call("e", "edit_image", "mine"),
      ]),
      false,
    )
    expect(model.items.map((row) => row.type)).toEqual(["tools", "image", "image", "tools"])
  })

  it("requests from before the board's metadata (converter 2) still draw as prompts", () => {
    const m = buildItemModel(
      {
        items: [{ id: "c", type: "tool_call", name: "Bash", kind: "shell", input: { command: "ls" }, status: "running", created_at: at(0) }],
        requests: [{ id: "r", type: "permission", name: "Bash", kind: "shell", input: { command: "ls" }, tool_call_id: "c", created_at: at(1) }],
      },
      true,
    )
    expect(m.items.map((i) => i.type)).toEqual(["tools", "permission"])
    const prompt = m.items[1]
    expect(prompt?.type === "permission" ? prompt.data : null).toEqual({
      request_id: "r",
      status: "pending",
      tool_use_id: "c",
      tool_name: "Bash",
      input: { command: "ls" },
    })
  })

  it("an ACP agent's prompt, which the board asks as Codex's, is the agent's, not Codex's (HE-69)", () => {
    const m = buildItemModel({ items: [], requests: [codexPrompt("acp", { agent: "acp" }), codexPrompt("codex", {})] }, true)
    const askers = m.items.map((i) => (i.type === "permission" ? askerName(i.data.agent) : null))
    expect(askers).toEqual(["The agent", "Codex"])
  })

  it("a model fallback's notice is the board's warning with Claude Code's text, not the agent's words (HE-59)", () => {
    const m = buildItemModel(
      whole([
        {
          id: "legacy:1",
          type: "notice",
          level: "warning",
          text: "Opus 5.5's safeguards flagged this session, so Opus 4.8 answers it from here.",
          detail: "Opus 4.8 is answering instead.",
          created_at: at(1),
        },
      ]),
      false,
    )
    expect(m.items).toEqual([
      {
        type: "event",
        key: "1",
        level: "warn",
        text: "Opus 5.5's safeguards flagged this session, so Opus 4.8 answers it from here.",
        detail: "Opus 4.8 is answering instead.",
      },
    ])
  })

  it("what an event leaves as it was stays the same objects", () => {
    const before = whole([{ id: "legacy:1", type: "user_message", text: "Go" }, text(2, "One"), text(3, "Two")])
    const prev = buildItemModel(before, true)
    const after = applyEvent({ ...before, seq: 3 }, { type: "item.added", thread_id: T, seq: 4, item: text(4, "Three") })
    const next = buildItemModel(after, true, prev)
    expect(next.items.slice(0, 3)).toEqual(prev.items)
    prev.items.forEach((row, i) => expect(next.items[i]).toBe(row))
    expect(buildItemModel(after, true, next).items, "nothing new: the same rows").toBe(next.items)
  })

  it("a window shows its last items, and with every earlier page put in, the whole thread", () => {
    const items: Array<Item> = [{ id: "legacy:1", type: "user_message", text: "Go" }, subagent("toolu_sub", "Look", "Look around", false)]
    for (let i = 0; i < 20; i++) items.push(text(10 + i, `Finding ${i}`, i % 2 === 0 ? "toolu_sub" : undefined))
    const all = whole(items)
    const full = buildItemModel(all, true)
    let w = snapshotWindow(all, 6)
    expect(w.start ?? 0).toBeGreaterThan(0)
    const shown = buildItemModel(w, true)
    // The window's rows are the thread's last ones; the subagent its items belong to is known, though its call is before it.
    expect(shown.items).toEqual(full.items.slice(-shown.items.length))
    expect([...shown.subagents.keys()]).toEqual(["toolu_sub"])
    while (w.start) w = withPage(w, itemPage(all, w.start, 5))
    const paged = buildItemModel(w, true)
    expect(paged.items).toEqual(full.items)
    expect(paged.childItems).toEqual(full.childItems)
    expect(paged.subagents).toEqual(full.subagents)
  })

  // HA-218 review: a window's context had only the subagents still running, so a long thread's earlier subagents that
  // had ended were missing from its Agents list.
  it("a long thread's window lists every subagent before it", () => {
    const items: Array<Item> = [
      { id: "legacy:1", type: "user_message", text: "Go" },
      subagent("toolu_sub", "Look", "Look around", false),
      text(3, "Looking.", "toolu_sub"),
      subagent("toolu_bg", "Away", "Go away", true),
    ]
    for (let i = 0; i < 400; i++) items.push(text(10 + i, `Reply ${i}`))
    const w = snapshotWindow(whole(items), 300)
    expect(w.start ?? 0).toBeGreaterThan(3)
    const m = buildItemModel(w, false)
    const subs = [...m.subagents.values()].toSorted((a, b) => a.id.localeCompare(b.id))
    expect(
      subs.map(({ id, description, prompt, background, status, summary, toolUses }) => ({ id, description, prompt, background, status, summary, toolUses })),
    ).toEqual([
      { id: "toolu_bg", description: "Away", prompt: "Go away", background: true, status: "completed", summary: "Back", toolUses: undefined },
      { id: "toolu_sub", description: "Look", prompt: "Look around", background: false, status: "completed", summary: undefined, toolUses: 2 },
    ])
    // Its rows are the window's: the subagents' calls aren't drawn until their page loads.
    expect(m.items.every((r) => r.type === "text")).toBe(true)
  })

  it("a quiz question's card is its own row, with its prompt, hint and how it settled (HE-130)", () => {
    const card = {
      subject_id: "s1",
      question_id: "q1",
      number: 3,
      kind: "pick",
      objectives: ["O1"],
      final: false,
      options: ["A", "B"],
      starter: null,
      language: null,
    }
    const quiz = (id: string, resolution?: ThreadRequest["resolution"], hint?: string): ThreadRequest => ({
      id,
      type: "question",
      questions: [
        {
          id: "q",
          question: hint === undefined ? "Which **one**?" : `Which **one**?\n\n**Hint:** ${hint}`,
          options: [{ label: "A" }, { label: "B" }, { label: "Hint" }, { label: "I don't know" }],
          multi_select: false,
          allow_other: true,
        },
      ],
      created_at: at(1),
      metadata: { call_id: "c", quiz: hint === undefined ? card : { ...card, hint } },
      ...(resolution === undefined ? {} : { resolution }),
    })
    const m = buildItemModel(
      {
        items: [],
        requests: [
          quiz("legacy:1", { outcome: "answer", answers: { q: ["Hint"] } }),
          quiz("legacy:2", { outcome: "cancel", message: "A hint was given: answer on the card below" }),
          quiz("legacy:3", { outcome: "answer", answers: { q: ["B"] } }, "It's not A"),
          quiz("legacy:4", { outcome: "cancel", message: "Not answered" }),
          quiz("legacy:5"),
        ],
      },
      false,
    )
    const rows = m.items.map((r) => (r.type === "quiz" ? [r.id, r.data.status, r.data.prompt, r.data.card.hint ?? null, r.data.answer ?? null] : r.type))
    expect(rows).toEqual([
      [1, "answered", "Which **one**?", null, { choices: ["Hint"], text: null }],
      [2, "hinted", "Which **one**?", null, null],
      [3, "answered", "Which **one**?", "It's not A", { choices: ["B"], text: null }],
      [4, "unanswered", "Which **one**?", null, null],
      [5, "pending", "Which **one**?", null, null],
    ])
  })
})
