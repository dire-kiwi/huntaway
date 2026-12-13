import { assert, describe, it } from "@effect/vitest"
import { Result } from "effect"
import { parseEditorFence } from "@huntaway/contracts"
import * as G from "./guideText.ts"

const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const PAGE =
  '# How a chart runs\n\nA chart starts in its first state.\n\n```ts\n# not a title\nconst a = 1\n```\n\n```editor repo:src/run.ts lines=3-9 title="The loop"\n```\n\n~~~answer\nThe **first** one.\n~~~'

describe("a guide's page", () => {
  it("has its fences in order, with what follows their ticks and where they start", () => {
    const got = G.fencesOf(PAGE).map((f) => `${f.lang}|${f.meta}|${f.line}|${f.body}`)
    eq(got, ["ts||5|# not a title\nconst a = 1", 'editor|repo:src/run.ts lines=3-9 title="The loop"|10|', "answer||13|The **first** one."])
    eq(
      G.fencesOf("````md\n```ts\nx\n```\n````\n```js\nopen").map((f) => `${f.lang}|${f.body}`),
      ["md|```ts\nx\n```", "js|open"],
    )
  })
  it("takes its title from its first heading outside a fence, and counts its words", () => {
    const got = [
      G.titleOf(PAGE),
      G.titleOf("```md\n# In a fence\n```\n\nNo heading."),
      G.titleOf("Intro\n\n#   Spaced   ##\n"),
      G.wordsIn("One two, three — 4."),
    ]
    eq(got, ["How a chart runs", null, "Spaced", 4])
  })
  it("is named for its file under guide/", () => {
    const got = ["index.md", "ideas/how-it-runs.md", "notes.txt", "a page.md", "../escape.md"].map(G.pagePathOf)
    eq(got, ["index", "ideas/how-it-runs", null, null, null])
  })
  it("is put in the order given, or index first and the rest by name", () => {
    eq(Result.getOrThrow(G.orderPages(["walkthrough", "index", "idea"], undefined)), { pages: ["index", "idea", "walkthrough"], left: [] })
    eq(Result.getOrThrow(G.orderPages(["a", "index", "b"], ["b", "index.md"])), { pages: ["b", "index"], left: ["a"] })
    assert.include(Result.getOrThrow(Result.flip(G.orderPages(["index"], ["index", "gone"]))), "guide/gone.md isn't there")
    assert.include(Result.getOrThrow(Result.flip(G.orderPages(["index"], ["index", "index"]))), "twice")
  })
  it("is checked: its editors read, what stops it said, what to look at again warned", () => {
    const good = G.checkPage("run", PAGE)
    eq([good.errors, good.warnings], [[], []])
    eq(
      good.editors.map((e) => [e.line, e.block.file, e.block.lines, e.block.title]),
      [[10, { root: "repo", path: "src/run.ts" }, { start: 3, end: 9 }, "The loop"]],
    )
    const bad = G.checkPage(
      "x",
      "No title.\n\n```editor src/run.ts\n```\n\n```editor repo:a.ts lines=9-3\n```\n\n<Details>old</Details>\n\n```editor work:e.ts\nbody\n```\n",
    )
    assert.strictEqual(bad.errors.length, 2)
    assert.include(bad.errors[0] ?? "", "x.md:3: an editor names its file first")
    assert.include(bad.errors[1] ?? "", "x.md:6: lines is one line")
    eq(
      bad.warnings.map((w) => w.slice(0, 24)),
      ["x.md:11: an editor shows", 'x.md has no "# Title" he', "x.md has <Details>, a Do"],
    )
    eq(G.checkPage("e", "  \n").errors, ["e.md is empty"])
  })
})

describe("a question whose page is taken out of the guide", () => {
  const pages = [
    { path: "index", content: "# The language\n\nA chart has states.", files: [] },
    { path: "running", content: "# Running\n\nEvents move a chart from **state** to `state`.", files: ["repo:src/run.ts"] },
    { path: "ending", content: "# Ending\n\nA chart ends in its last state.", files: ["work:exercises/end.ts"] },
  ]
  const at = (quote: string, anchor: Parameters<typeof G.homeOf>[0]["anchor"] = {}, list = pages) => G.homeOf({ quote, anchor }, list)
  it("goes to the page that has its passage, whatever Markdown is around its words", () => {
    eq([at("from state to state"), at("its last state"), at("state", { before: "ends in its last " }), at("state")], ["running", "ending", "ending", "index"])
  })
  it("goes to the page with its editor's file, and to the first page when nothing places it", () => {
    const got = [
      at("x", { file: { root: "work", path: "exercises/end.ts" } }),
      at("x", { file: { root: "repo", path: "src/gone.ts" } }),
      at("words that were rewritten"),
      at(""),
      at("x", {}, []),
    ]
    eq(got, ["ending", "index", "index", "index", null])
  })
})

const read = (meta: string) => Result.getOrThrow(parseEditorFence(meta))
const refused = (meta: string) => Result.getOrThrow(Result.flip(parseEditorFence(meta)))

describe("an editor fence", () => {
  it("names its file, and may say its lines, its height, its title and that it's only shown", () => {
    eq(read("repo:packages/a/src/x.ts"), { file: { root: "repo", path: "packages/a/src/x.ts" }, lines: null, height: null, title: null, readonly: false })
    const full = read('work:exercises/one.rs lines=4 height=12 readonly title="Try it"')
    eq(full, { file: { root: "work", path: "exercises/one.rs" }, lines: { start: 4, end: 4 }, height: 12, title: "Try it", readonly: true })
  })
  it("is refused with what it takes", () => {
    assert.include(refused(""), "names its file first")
    assert.include(refused("docs:x.md"), "names its file first")
    assert.include(refused("repo:../secrets"), "isn't a path inside the repository")
    assert.include(refused("work:/etc/passwd"), "isn't a path inside your folder")
    assert.include(refused("repo:x.ts lines=0-3"), "lines is one line")
    assert.include(refused("repo:x.ts height=400"), "height is a number of lines")
    assert.include(refused("repo:x.ts wide"), 'not "wide"')
  })
})
