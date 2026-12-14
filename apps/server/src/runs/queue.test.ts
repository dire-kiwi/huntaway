import { assert, describe, it } from "@effect/vitest"
import { combine, decideSend, isCompact, newCommand, outputStyleCommand, plainAhead, reachesAgent, takenAtStart } from "./queue.ts"
import type { SendFacts } from "./queue.ts"

const facts = (over: Partial<SendFacts> = {}): SendFacts => ({
  task: { kind: "task", task_type: null, merging: false, merge_approval: null, session_id: "s1", queued_message: null },
  message: { text: "go", source: "user" },
  plan: false,
  project: null,
  activeMerge: null,
  live: null,
  agents: true,
  unmet: [],
  ...over,
})
const task = facts().task
const check = (over: Partial<SendFacts>, expected: unknown) => assert.deepStrictEqual(decideSend(facts(over)), expected)
const live = { kind: "prompt", phase: "running", acceptsInput: true, betweenTurns: false, writesDocuments: false } as const
const rows = (...texts: ReadonlyArray<string>) => texts.map((text) => ({ text }))
const boardMsg = { text: "go", source: "board", auto: true } as const
const u = (text: string, more: { readonly queue?: boolean } = {}) => ({ text, source: "user" as const, ...more })
const start = (take: "Ahead" | "Only" | "No", kind: "prompt" | "compact" | "review" = "prompt") => ({ _tag: "Start", kind, take })
const refuse = (refusal: unknown) => ({ _tag: "Refuse", refusal })
const steer = { _tag: "Steer" }
const queue = { _tag: "Queue" }

describe("decideSend", () => {
  it("doesn't start a conversation that has no message (HE-105)", () => {
    const fresh = { ...task, session_id: null }
    for (const task_type of ["stack", "pen", "pens", "assistant"] as const) {
      check({ task: { ...fresh, task_type }, message: u(" ") }, { _tag: "Nothing" })
      assert.strictEqual(decideSend(facts({ task: { ...fresh, task_type } }))._tag, "Start")
    }
    assert.strictEqual(decideSend(facts({ task: fresh, message: u("") }))._tag, "Start")
  })

  it("starts a run, taking what is queued ahead of the message", () => {
    check({}, start("Ahead"))
    check({ message: null, task: { ...task, queued_message: "later" } }, start("Only"))
    check({ message: boardMsg }, start("No"))
    check({ message: { text: "review", source: "board", auto: true, review: true } }, start("No", "review"))
  })

  it("steers into a live run that takes input, or one being prepared, and queues for one that can't", () => {
    check({ live }, steer)
    check({ live: { ...live, phase: "preparing", acceptsInput: false } }, steer)
    check({ live: { ...live, acceptsInput: false } }, queue)
    check({ live: { ...live, kind: "compact" } }, queue)
    check({ live, message: u("/compact") }, queue)
    check({ live, plan: true, message: u("/plan it") }, queue)
    check({ live: { ...live, writesDocuments: true }, plan: true, message: u("/plan it") }, steer)
    check({ live, message: u("  ") }, { _tag: "Nothing" })
    check({ live, message: boardMsg }, refuse({ _tag: "AlreadyRunning" }))
  })

  it("queues a message to send after the turn, unless the turn is over already (HE-113)", () => {
    const later = u("and then this", { queue: true })
    check({ live, message: later }, queue)
    check({ live: { ...live, phase: "preparing", acceptsInput: false }, message: later }, queue)
    check({ live: { ...live, betweenTurns: true }, message: later }, steer)
    check({ message: later }, start("Ahead"))
  })

  it("splits the queue at a /compact or /plan, which goes alone (HE-113)", () => {
    assert.deepStrictEqual([plainAhead(rows("a", "b")), plainAhead(rows("a", "/compact", "b")), plainAhead(rows("/plan it", "b"))], [2, 1, 0])
    const cases: ReadonlyArray<readonly [ReadonlyArray<string>, "Only" | "Ahead", number]> = [
      [["a", "/compact", "b"], "Only", 1],
      [["/compact", "b"], "Only", 1],
      [["/compact", "b"], "Ahead", 0],
      [["a", "b"], "Ahead", 2],
      [[], "Only", 0],
      [["", "/plan it"], "Only", 2],
      [["", "/compact", "b"], "Only", 2],
      [["", "/plan it"], "Ahead", 1],
    ]
    for (const [list, mode, expected] of cases) assert.strictEqual(takenAtStart(rows(...list), mode), expected)
  })

  it("waits for dependencies, but not for a compaction, a merging task, the board's own message or a host without agents", () => {
    const unmet = ["WEB-1"]
    check({ unmet }, { _tag: "WaitForDependencies", unmet })
    check({ unmet, message: u("/compact") }, start("No", "compact"))
    check({ unmet, task: { ...task, merging: true } }, start("Ahead"))
    check({ unmet, message: boardMsg }, start("No"))
    check({ unmet, agents: false }, refuse({ _tag: "NoAgents" }))
  })

  it("holds a set's task its lead's run works in, whatever it's sent, until that run ends (HE-118)", () => {
    const held = { _tag: "HoldForLead", lead: "API-1" }
    check({ heldBy: "API-1" }, held)
    check({ heldBy: "API-1", message: null, task: { ...task, queued_message: "go" } }, held)
    check({ heldBy: "API-1", message: u("/compact") }, held)
    check({ heldBy: "API-1", message: boardMsg }, held)
    check({ heldBy: "API-1", project: { name: "Old", archived: true } }, refuse({ _tag: "Archived", project: "Old" }))
    check({ heldBy: null }, start("Ahead"))
  })

  it("refuses an archived project's thread, a queued merge's, and /compact with no conversation", () => {
    const merging = { ...task, merging: true }
    check({ project: { name: "Old", archived: true }, live }, refuse({ _tag: "Archived", project: "Old" }))
    check({ task: merging, activeMerge: { title: "Other" } }, refuse({ _tag: "MergeQueued", after: "Other" }))
    check({ task: { ...merging, merge_approval: "pending" }, activeMerge: { title: "Other" } }, start("Ahead"))
    check({ task: { ...task, session_id: null }, message: u("/compact") }, refuse({ _tag: "NoConversation" }))
    check({ message: null, task: { ...task, queued_message: "/compact" } }, start("Only", "compact"))
  })
})

const part = (source: "user" | "agent", hops: number) => ({ text: source, source, automation_run_id: null, hops })
const msg = (text: string, source: "user" | "agent" | "automation" | "routine", automation_run_id: string | null = null) => ({
  text,
  source,
  automation_run_id,
})

describe("the queue", () => {
  it("joins queued messages with a blank line; from other agents only if all of them are", () => {
    assert.deepStrictEqual(combine([msg("first", "user"), msg("second", "agent"), msg("third", "user")]), {
      text: "first\n\nsecond\n\nthird",
      fromAgent: false,
      userText: "first\n\nthird",
      routine: false,
      automationRuns: [],
      hops: 0,
    })
    assert.deepStrictEqual(combine([msg("a", "agent"), msg("", "automation", "ar1"), msg("b", "routine", "ar2")]), {
      text: "a\n\nb",
      fromAgent: false,
      userText: "",
      routine: false,
      automationRuns: ["ar1", "ar2"],
      hops: 0,
    })
    assert.deepStrictEqual(combine([msg("daily", "routine", "ar")]), {
      text: "daily",
      fromAgent: true,
      userText: null,
      routine: true,
      automationRuns: ["ar"],
      hops: 0,
    })
  })

  it("starts a run at the fewest hops of its parts: with the user's among them, none", () => {
    assert.deepStrictEqual(
      [
        combine([part("agent", 2), part("agent", 1)]).hops,
        combine([part("agent", 2), part("user", 0)]).hops,
        combine([{ text: "", source: "agent", automation_run_id: null, hops: 3 }]).hops,
        combine([]).hops,
      ],
      [1, 0, 3, 0],
    )
  })

  it("knows the board's commands, and not what only starts the same way", () => {
    assert.deepStrictEqual(["/compact", " /compact keep notes", "/compactly"].map(isCompact), [true, true, false])
    assert.deepStrictEqual(["/new", "/new  fix it ", "/newer"].map(newCommand), ["", "fix it", null])
    assert.deepStrictEqual(["/output-style", " /output-style  Explanatory ", "/output-styles", "use /output-style"].map(outputStyleCommand), [
      { name: "", rest: "" },
      { name: "Explanatory", rest: "" },
      null,
      null,
    ])
  })

  it("takes an `/output-style`'s name from its line, and what follows as a message for the agent", () => {
    assert.deepStrictEqual(outputStyleCommand("/output-style Explanatory\n\nAttached files:\n- a.png"), {
      name: "Explanatory",
      rest: "Attached files:\n- a.png",
    })
    assert.deepStrictEqual(outputStyleCommand("/output-style\nfix this"), { name: "", rest: "fix this" })
    assert.deepStrictEqual(["hi", "  ", "/output-style Explanatory", "/output-style\n", "/output-style X\n\nfix this", "/new"].map(reachesAgent), [
      true,
      false,
      false,
      false,
      true,
      true,
    ])
  })
})
