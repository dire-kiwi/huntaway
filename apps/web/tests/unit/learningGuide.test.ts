import { assert, describe, it } from "@effect/vitest"
import { blockOf, find, place, squash, type Block } from "../../src/components/learning/guide/anchors"
import { rowsOf } from "../../src/components/learning/guide/EditorBlock"
import { subjectRoute } from "../../src/components/learning/learning"
import { href, parse } from "../../src/router"

// HE-137: a subject's guide on the web (docs/plan/16-learning.md, "The guide on the web"): where a question asked about
// a passage is shown, the guide's addresses, and how tall an editor is.

const text = (t: string): Block => ({ text: t, file: null })
const PAGE: ReadonlyArray<Block> = [
  text("How a chart runs"),
  text("A chart starts in its first state. Events move it on."),
  { text: "", file: "repo:src/run.ts" },
  text("An event the state has no place for is dropped. A chart ends in its last state."),
  { text: "", file: "repo:src/run.ts" },
]

const asked = (quote: string, before?: string) => ({ quote, anchor: before === undefined ? {} : { before } })

describe("where a question on a guide's page is shown", () => {
  it("is under the block that has its passage, whatever white space is between its words", () => {
    assert.strictEqual(squash(" its  first\n state "), "itsfirststate")
    assert.strictEqual(blockOf(PAGE, asked("its first state")), 1)
    assert.strictEqual(blockOf(PAGE, asked("its\nfirst   state")), 1)
    assert.strictEqual(blockOf(PAGE, asked("is dropped")), 3)
  })

  it("is the block that has the passage after the words that came before it, when several have the passage", () => {
    assert.strictEqual(blockOf(PAGE, asked("state")), 1)
    assert.strictEqual(blockOf(PAGE, asked("state", "ends in its last ")), 3)
    // The words before it are gone from the page (it was published again): the first block with the passage.
    assert.strictEqual(blockOf(PAGE, asked("state", "words that were there ")), 1)
  })

  it("is under its editor's block for one asked in an editor, and nowhere when the page hasn't its passage any more", () => {
    assert.strictEqual(blockOf(PAGE, { quote: "return state", anchor: { file: { root: "repo", path: "src/run.ts" }, start: 3, end: 3 } }), 2)
    assert.isNull(blockOf(PAGE, { quote: "", anchor: { file: { root: "work", path: "exercises/one.ts" } } }))
    assert.isNull(blockOf(PAGE, asked("a passage that was rewritten")))
    assert.isNull(blockOf(PAGE, asked("")))
    // An editor's own text is never a passage's place.
    assert.isNull(blockOf([{ text: "its first state", file: "repo:a.ts" }], asked("its first state")))
  })

  it("gives each block its questions in the order asked, and the rest apart", () => {
    const comments = [
      { id: "c1", ...asked("is dropped") },
      { id: "c2", ...asked("its first state") },
      { id: "c3", ...asked("rewritten") },
      { id: "c4", ...asked("Events move") },
    ]
    const { byBlock, rest } = place(PAGE, comments)
    assert.deepStrictEqual(
      [...byBlock].map(([block, list]) => [block, list.map((c) => c.id)]),
      [
        [3, ["c1"]],
        [1, ["c2", "c4"]],
      ],
    )
    assert.deepStrictEqual(
      rest.map((c) => c.id),
      ["c3"],
    )
  })

  it("finds a passage's place in a block's text as the text has it", () => {
    const block = "A chart starts in its\n  first state.  The state after is its next."
    assert.deepStrictEqual(find(block, "its first state"), { start: 18, end: 35 })
    assert.strictEqual(block.slice(18, 35), "its\n  first state")
    // After the words before it, when they're there.
    const second = find(block, "state", "The ")
    assert.strictEqual(block.slice(second?.start, second?.end), "state")
    assert.strictEqual(second?.start, 42)
    assert.strictEqual(find(block, "state", "words that aren't there")?.start, 30)
    assert.isNull(find(block, "last state"))
    assert.isNull(find(block, "  "))
  })
})

describe("a guide's address", () => {
  it("is the subject's page, then guide and the page being read", () => {
    assert.deepStrictEqual(parse("/p/pr1/learn/s1"), { name: "learn", projectId: "pr1", subject: "s1" })
    assert.deepStrictEqual(parse("/p/pr1/learn/s1/guide"), { name: "learn", projectId: "pr1", subject: "s1", guide: "" })
    assert.deepStrictEqual(parse("/p/pr1/learn/s1/guide/how-it-runs"), { name: "learn", projectId: "pr1", subject: "s1", guide: "how-it-runs" })
    assert.deepStrictEqual(parse("/p/pr1/learn/s1/guide/ideas/a%20chart"), { name: "learn", projectId: "pr1", subject: "s1", guide: "ideas/a chart" })
    assert.strictEqual(href({ name: "learn", projectId: "pr1", subject: "s1" }), "/p/pr1/learn/s1")
    assert.strictEqual(href(subjectRoute({ projectId: "pr1" }, "s1", "")), "/p/pr1/learn/s1/guide")
    assert.strictEqual(href(subjectRoute({ projectId: "pr1" }, "s1", "ideas/a chart")), "/p/pr1/learn/s1/guide/ideas/a%20chart")
    assert.strictEqual(href(subjectRoute({ projectId: "pr1" }, "s1")), "/p/pr1/learn/s1")
    // HE-135: a subject of no project is on its profile's Learn page, its guide with it.
    assert.deepStrictEqual(parse("/profile/me/learn/s2/guide/sources"), { name: "profileLearn", profile: "me", subject: "s2", guide: "sources" })
    assert.strictEqual(href(subjectRoute({ profile: "me" }, "s2", "")), "/profile/me/learn/s2/guide")
    assert.strictEqual(href(subjectRoute({ profile: "me" }, "s2")), "/profile/me/learn/s2")
    // The project's Learn page has no guide.
    assert.strictEqual(href({ name: "learn", projectId: "pr1", guide: "x" }), "/p/pr1/learn")
  })
})

describe("an editor's height", () => {
  it("is what its fence says, else the lines it's about with one around them, else its file's, within bounds", () => {
    assert.strictEqual(rowsOf({ height: 12, lines: { start: 3, end: 5 } }, 200, false), 12)
    assert.strictEqual(rowsOf({ height: null, lines: { start: 10, end: 14 } }, 200, false), 7)
    assert.strictEqual(rowsOf({ height: null, lines: null }, 2, false), 3)
    assert.strictEqual(rowsOf({ height: null, lines: null }, 9, false), 9)
    assert.strictEqual(rowsOf({ height: null, lines: null }, 200, false), 18)
    // Made taller: its file's lines, up to the most an editor shows.
    assert.strictEqual(rowsOf({ height: 5, lines: null }, 30, true), 30)
    assert.strictEqual(rowsOf({ height: null, lines: null }, 200, true), 40)
  })
})
