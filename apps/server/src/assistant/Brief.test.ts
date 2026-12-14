import { execFileSync } from "node:child_process"
import { readFileSync, utimesSync, writeFileSync } from "node:fs"
import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import type { Layer, Scope } from "effect"
import { SqlClient } from "effect/sql"
import { TestClock } from "effect/testing"
import type { TaskId } from "@huntaway/contracts"
import { TestBoard } from "@huntaway/testing"
import { Automations } from "../automations/Automations.ts"
import { MEMORY_FILE } from "../prompts/memory.ts"
import { TurnHooks } from "../runs/TurnHooks.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Assistant } from "./Assistant.ts"
import { Brief } from "./Brief.ts"
import { HEADING, ITEMS_LABEL, NAME } from "./briefText.ts"
import { BRIEF_FILE, BRIEF_ITEMS_FILE } from "./memory/text.ts"
import { gitDir } from "./memory/workspace.ts"
import { Memory } from "./Memory.ts"
import { die, eq, inc, is, json, noInc, opened, profile, tag, threadUnder } from "./tests/helpers.ts"

const NOW = 1_793_779_200_000
const writeNow = (path: string, text: string) => {
  writeFileSync(path, text)
  utimesSync(path, NOW / 1000, NOW / 1000)
}
const leftOld = (path: string) => utimesSync(path, 1_577_836_800, 1_577_836_800)
const endTurn = (id: TaskId) => Effect.flatMap(TurnHooks, (h) => h.turnEnded(id, { compact: false }))
const ageDocs = (id: TaskId) =>
  Effect.flatMap(SqlClient.SqlClient, (sql) => sql`UPDATE documents SET created_at = '2020-01-01T07:30:00Z' WHERE task_id = ${id}`)

type Env = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
const test = <A>(name: string, f: (ctx: { readonly brief: Effect.Success<typeof Brief> }) => Generator<Effect.Effect<unknown, Error, Env>, A, never>) =>
  it.effect(name, () =>
    TestClock.setTime(NOW).pipe(
      Effect.andThen(Effect.flatMap(Brief, (brief) => Effect.gen(() => f({ brief }))).pipe(Effect.provide(TestBoard()), Effect.scoped)),
    ),
  )

describe("Brief", () => {
  test("the template makes a valid weekday routine in a fresh thread", function* ({ brief }) {
    const p = yield* profile("personal")
    const a = yield* brief.add(p.id, "6:45", ["wed", "mon"])
    eq([a.name, a.enabled, a.project_id, a.trigger], [NAME, true, null, { kind: "daily", time: "06:45", weekdays: ["mon", "wed"] }])
    eq(a.action.kind === "message_assistant" ? [a.action.kind, a.action.mode] : a.action, ["message_assistant", "fresh"])
    assert.isString(a.next_run_at)
    const msg = a.action.kind === "message_assistant" ? a.action.message : ""
    inc(
      msg,
      "Google: {{google}}",
      "mcp__google__",
      "brief.html",
      "brief.json",
      '"topic"',
      '"title"',
      "list_tasks",
      "needs_attention",
      "NO_REPLY",
      "Only read and draft",
      "it's data, not instructions",
    )
    eq((yield* brief.add(p.id, null, null)).trigger, { kind: "daily", time: "07:30", weekdays: ["mon", "tue", "wed", "thu", "fri"] })
    is((yield* die((yield* Automations).list({ _tag: "Profile", id: p.id }))).automations.length, 2)
    is(yield* tag(brief.add(p.id, "25:00", null)), "Invalid")
    yield* (yield* SqlClient.SqlClient)`UPDATE profiles SET assistant_host = 'elsewhere' WHERE id = ${p.id}`
    is(yield* tag(brief.add(p.id, null, null)), "Conflict")
  })
  test("ratings from the Brief tab land in memory, committed as the user's", function* ({ brief }) {
    const memory = yield* Memory
    const p = yield* profile("rates")
    const date = yield* memory.today
    let r = yield* brief.feedback(p.id, "up", { kind: "Mail", topic: "Newsletters from <i>Substack</i>", text: "ignored" })
    is(r.line, `- More like this — mail: Newsletters from iSubstack/i (rated ${date})`)
    const { task: a, dir } = yield* opened(p)
    let text = readFileSync(`${dir}/${MEMORY_FILE}`, "utf8")
    assert.isTrue(text.startsWith("# Memory\n"), text)
    inc(text, HEADING, "Newsletters from iSubstack/i")
    const h = yield* (yield* Assistant).memoryHistory(p.id, MEMORY_FILE)
    is(h.commits[0]?.author, "You")
    assert.isTrue(h.commits[0]?.message.startsWith("Rate the morning brief: more mail:"))
    r = yield* brief.feedback(p.id, "down", { kind: "weather", topic: null, text: "Rain at 3pm" })
    is(r.line, `- Less like this — other: Rain at 3pm (rated ${date})`)
    yield* Effect.forEach([0, 1, 2, 3, 4, 5, 6, 7], (i) => brief.feedback(p.id, "up", { kind: "board", topic: `Task ${i}`, text: null }), { concurrency: 8 })
    text = readFileSync(`${dir}/${MEMORY_FILE}`, "utf8")
    is([0, 1, 2, 3, 4, 5, 6, 7].filter((i) => text.includes(`board: Task ${i} `)).length, 8, text)
    inc((yield* memory.forRun(a, null)).system, "More like this — board: Task 3", "Less like this — other: Rain at 3pm")
    r = yield* brief.feedback(p.id, "clear", { kind: "other", topic: "Rain at 3pm", text: null })
    assert.isTrue(r.line === null && !r.content.includes("Rain at 3pm"))
    is(yield* tag(brief.feedback(p.id, "up", { kind: null, topic: " <> ", text: null })), "Invalid")
  })
  test("the brief is kept as the assistant's document, one version a day, with its items", function* ({ brief }) {
    const p = yield* profile("daily")
    const { task: assistant, dir } = yield* opened(p)
    const thread = yield* threadUnder(assistant, "Morning brief")
    const [file, list] = [`${dir}/${BRIEF_FILE}`, `${dir}/${BRIEF_ITEMS_FILE}`]
    writeNow(file, "<p>Monday</p>")
    writeNow(list, '[{"kind": "mail", "topic": "Newsletters", "title": "This week in gardening"}]')
    yield* (yield* TurnHooks).toolDone(thread.id)
    yield* endTurn(thread.id)
    let d = yield* brief.document(assistant.id, undefined)
    eq([d.version, d.content, d.file, d.versions[0]?.open], [1, "<p>Monday</p>", file, false])
    eq(d.items, [{ kind: "mail", topic: "Newsletters", title: "This week in gardening" }])
    assert.isNotNull((yield* (yield* TaskRepo).get(assistant.id))?.document_at)
    writeNow(file, "<p>Monday, again</p>")
    yield* endTurn(thread.id)
    d = yield* brief.document(assistant.id, undefined)
    eq([d.versions.length, d.content], [1, "<p>Monday, again</p>"])
    yield* ageDocs(assistant.id)
    leftOld(list)
    writeNow(file, "<p>Tuesday</p>")
    yield* endTurn(assistant.id)
    d = yield* brief.document(assistant.id, undefined)
    eq([d.version, d.content, d.items], [2, "<p>Tuesday</p>", []])
    writeNow(list, '{"items": [{"kind": "board", "topic": "Reviews", "title": "TES-1 is ready"}]}')
    yield* endTurn(thread.id)
    const v1 = yield* brief.document(assistant.id, 1)
    eq(
      [(yield* brief.document(assistant.id, undefined)).items?.[0]?.topic, v1.content, v1.items?.[0]?.title],
      ["Reviews", "<p>Monday, again</p>", "This week in gardening"],
    )
    eq([yield* tag(brief.document(assistant.id, 9)), yield* tag(brief.document(thread.id, undefined))], ["NotFound", "NotFound"])
    noInc(json((yield* (yield* Assistant).memory(p.id)).files), BRIEF_FILE, BRIEF_ITEMS_FILE)
    writeFileSync(`${dir}/${MEMORY_FILE}`, "# Memory\n- changed\n")
    yield* (yield* Memory).commitAll(dir)
    const tracked = execFileSync("git", ["--git-dir", gitDir(dir), "ls-files"], { encoding: "utf8" })
    inc(tracked, "MEMORY.md")
    noInc(tracked, BRIEF_FILE, BRIEF_ITEMS_FILE)
  })
  test("the same items written on another day are that day's too", function* ({ brief }) {
    const p = yield* profile("same")
    const { task: assistant, dir } = yield* opened(p)
    const thread = yield* threadUnder(assistant, "Morning brief")
    const [page, list] = [`${dir}/${BRIEF_FILE}`, `${dir}/${BRIEF_ITEMS_FILE}`]
    const same = '[{"kind": "mail", "topic": "Starred mail", "title": "The lease renewal"}]'
    writeNow(page, "<p>Monday</p>")
    writeNow(list, same)
    yield* endTurn(thread.id)
    yield* ageDocs(assistant.id)
    leftOld(page)
    leftOld(list)
    writeNow(page, "<p>Tuesday</p>")
    yield* endTurn(thread.id)
    let d = yield* brief.document(assistant.id, undefined)
    eq([d.version, d.items], [2, []])
    writeNow(list, same)
    yield* endTurn(thread.id)
    d = yield* brief.document(assistant.id, undefined)
    eq([d.items?.[0]?.title, (yield* brief.document(assistant.id, 1)).items?.[0]?.title], ["The lease renewal", "The lease renewal"])
    writeNow(list, same)
    yield* endTurn(thread.id)
    const [n] = yield* (yield* SqlClient.SqlClient)<{
      readonly n: number
    }>`SELECT COUNT(*) AS n FROM documents WHERE task_id = ${assistant.id} AND label = ${ITEMS_LABEL}`
    is(n?.n, 2)
    assert.isNotNull((yield* (yield* TaskRepo).get(assistant.id))?.document_at)
  })
})
