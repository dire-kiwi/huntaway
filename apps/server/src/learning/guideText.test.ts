import { assert, describe, it } from "@effect/vitest"
import { Result } from "effect"
import { parseEditorFence } from "@huntaway/contracts"
import { checkPage, fencesOf, homeOf, orderPages, pagePathOf, titleOf, wordsIn } from "./guideText.ts"

// What a guide's pages are read for when they're published (HE-137).

const PAGE = [
  "# How a chart runs",
  "",
  "A chart starts in its first state.",
  "",
  "```ts",
  "# not a title",
  "const a = 1",
  "```",
  "",
  '```editor repo:src/run.ts lines=3-9 title="The loop"',
  "```",
  "",
  "~~~answer",
  "The **first** one.",
  "~~~",
].join("\n")

describe("a guide's page", () => {
  it("has its fences in order, with what follows their ticks and where they start", () => {
    assert.deepStrictEqual(
      fencesOf(PAGE).map((f) => [f.lang, f.meta, f.line, f.body]),
      [
        ["ts", "", 5, "# not a title\nconst a = 1"],
        ["editor", 'repo:src/run.ts lines=3-9 title="The loop"', 10, ""],
        ["answer", "", 13, "The **first** one."],
      ],
    )
    // One left open runs to the end; a longer fence holds a shorter one.
    assert.deepStrictEqual(
      fencesOf("````md\n```ts\nx\n```\n````\n```js\nopen").map((f) => [f.lang, f.body]),
      [
        ["md", "```ts\nx\n```"],
        ["js", "open"],
      ],
    )
  })

  it("takes its title from its first heading outside a fence, and counts its words", () => {
    assert.strictEqual(titleOf(PAGE), "How a chart runs")
    assert.isNull(titleOf("```md\n# In a fence\n```\n\nNo heading."))
    assert.strictEqual(titleOf("Intro\n\n#   Spaced   ##\n"), "Spaced")
    assert.strictEqual(wordsIn("One two, three — 4."), 4)
  })

  it("is named for its file under guide/", () => {
    assert.strictEqual(pagePathOf("index.md"), "index")
    assert.strictEqual(pagePathOf("ideas/how-it-runs.md"), "ideas/how-it-runs")
    assert.isNull(pagePathOf("notes.txt"))
    assert.isNull(pagePathOf("a page.md"))
    assert.isNull(pagePathOf("../escape.md"))
  })

  it("is put in the order given, or index first and the rest by name", () => {
    assert.deepStrictEqual(Result.getOrThrow(orderPages(["walkthrough", "index", "idea"], undefined)), { pages: ["index", "idea", "walkthrough"], left: [] })
    assert.deepStrictEqual(Result.getOrThrow(orderPages(["a", "index", "b"], ["b", "index.md"])), { pages: ["b", "index"], left: ["a"] })
    assert.include(Result.getOrThrow(Result.flip(orderPages(["index"], ["index", "gone"]))), "guide/gone.md isn't there")
    assert.include(Result.getOrThrow(Result.flip(orderPages(["index"], ["index", "index"]))), "twice")
  })

  it("is checked: its editors read, what stops it said, what to look at again warned", () => {
    const good = checkPage("run", PAGE)
    assert.deepStrictEqual([good.errors, good.warnings], [[], []])
    assert.deepStrictEqual(
      good.editors.map((e) => [e.line, e.block.file, e.block.lines, e.block.title]),
      [[10, { root: "repo", path: "src/run.ts" }, { start: 3, end: 9 }, "The loop"]],
    )
    const bad = checkPage(
      "x",
      "No title.\n\n```editor src/run.ts\n```\n\n```editor repo:a.ts lines=9-3\n```\n\n<Details>old</Details>\n\n```editor work:e.ts\nbody\n```\n",
    )
    assert.strictEqual(bad.errors.length, 2)
    assert.include(bad.errors[0] ?? "", "x.md:3: an editor names its file first")
    assert.include(bad.errors[1] ?? "", "x.md:6: lines is one line")
    assert.deepStrictEqual(
      bad.warnings.map((w) => w.slice(0, 24)),
      ["x.md:11: an editor shows", 'x.md has no "# Title" he', "x.md has <Details>, a Do"],
    )
    assert.deepStrictEqual(checkPage("e", "  \n").errors, ["e.md is empty"])
  })
})

describe("a question whose page is taken out of the guide", () => {
  const pages = [
    { path: "index", content: "# The language\n\nA chart has states.", files: [] },
    { path: "running", content: "# Running\n\nEvents move a chart from **state** to `state`.", files: ["repo:src/run.ts"] },
    { path: "ending", content: "# Ending\n\nA chart ends in its last state.", files: ["work:exercises/end.ts"] },
  ]

  it("goes to the page that has its passage, whatever Markdown is around its words", () => {
    assert.strictEqual(homeOf({ quote: "from state to state", anchor: {} }, pages), "running")
    assert.strictEqual(homeOf({ quote: "its last state", anchor: {} }, pages), "ending")
    // The words before it tell one page's passage from another's.
    assert.strictEqual(homeOf({ quote: "state", anchor: { before: "ends in its last " } }, pages), "ending")
    assert.strictEqual(homeOf({ quote: "state", anchor: {} }, pages), "index")
  })

  it("goes to the page with its editor's file, and to the first page when nothing places it", () => {
    assert.strictEqual(homeOf({ quote: "x", anchor: { file: { root: "work", path: "exercises/end.ts" } } }, pages), "ending")
    assert.strictEqual(homeOf({ quote: "x", anchor: { file: { root: "repo", path: "src/gone.ts" } } }, pages), "index")
    assert.strictEqual(homeOf({ quote: "words that were rewritten", anchor: {} }, pages), "index")
    assert.strictEqual(homeOf({ quote: "", anchor: {} }, pages), "index")
    assert.isNull(homeOf({ quote: "x", anchor: {} }, []))
  })
})

const read = (meta: string) => Result.getOrThrow(parseEditorFence(meta))
const refused = (meta: string) => Result.getOrThrow(Result.flip(parseEditorFence(meta)))

describe("an editor fence", () => {
  it("names its file, and may say its lines, its height, its title and that it's only shown", () => {
    assert.deepStrictEqual(read("repo:packages/a/src/x.ts"), {
      file: { root: "repo", path: "packages/a/src/x.ts" },
      lines: null,
      height: null,
      title: null,
      readonly: false,
    })
    assert.deepStrictEqual(read('work:exercises/one.rs lines=4 height=12 readonly title="Try it"'), {
      file: { root: "work", path: "exercises/one.rs" },
      lines: { start: 4, end: 4 },
      height: 12,
      title: "Try it",
      readonly: true,
    })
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
