/// <reference types="node" />
import { assert, beforeEach, describe, it as test } from "@effect/vitest"
import { parseDiff, unquote } from "../../src/components/changes/diffs"
import { highlightable, langFor, MAX_LINES, sidesOf } from "../../src/components/changes/highlight"

const nth = <T>(list: ReadonlyArray<T>, i = 0): T => {
  const x = list[i]
  if (x === undefined) throw new Error(`nothing at ${i}`)
  return x
}
const first = (patch: string) => nth(parseDiff(patch))
const at = (hunk: number, ...lines: number[]) => lines.map((line) => ({ hunk, line }))

const store = new Map<string, string>()
Object.defineProperty(globalThis, "window", {
  value: {
    localStorage: {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => store.set(k, v),
      removeItem: (k: string) => store.delete(k),
    },
    addEventListener: () => {},
  },
})

const {
  commentLines: picked,
  editComment,
  getReview,
  lineRange,
  openDraft,
  removeComments,
  reviewMessage,
  saveDraft,
  setDraftNote,
  withComments,
  clearReview,
} = await import("../../src/components/changes/lineComments")

const commentLines = (...args: Parameters<typeof picked>) => {
  const c = picked(...args)
  if (!c) throw new Error("no lines")
  return c
}

describe("diffs", () => {
  test("reads files, hunks and line numbers", () => {
    const patch = `diff --git a/src/a.ts b/src/a.ts
index 1111111..2222222 100644
--- a/src/a.ts
+++ b/src/a.ts
@@ -1,3 +1,3 @@ function f() {
 one
-two
+TWO
 three
@@ -10 +10,2 @@
 ten
+eleven
\\ No newline at end of file
diff --git a/new file b/new file
new file mode 100644
index 0000000..3333333
--- /dev/null
+++ b/new file
@@ -0,0 +1 @@
+x
diff --git a/old b/renamed
similarity index 90%
rename from old
rename to renamed
diff --git a/img.png b/img.png
deleted file mode 100644
index 4444444..0000000
Binary files a/img.png and /dev/null differ
`
    const all = parseDiff(patch)
    const [a, n, r, img] = [nth(all, 0), nth(all, 1), nth(all, 2), nth(all, 3)]
    assert.deepStrictEqual([a.path, a.adds, a.dels, a.hunks.length, nth(a.hunks).heading], ["src/a.ts", 2, 1, 2, " function f() {"])
    assert.deepStrictEqual(
      nth(a.hunks).lines.map((l) => [l.kind, l.text, l.old, l.new]),
      [
        [" ", "one", 1, 1],
        ["-", "two", 2, undefined],
        ["+", "TWO", undefined, 2],
        [" ", "three", 3, 3],
      ],
    )
    assert.deepStrictEqual(
      nth(a.hunks, 1).lines.map((l) => [l.kind, l.noEol]),
      [
        [" ", false],
        ["+", true],
      ],
    )
    assert.deepStrictEqual([n.path, n.oldPath, n.newPath, nth(n.hunks).oldCount, nth(n.hunks).newCount], ["new file", null, "new file", 0, 1])
    assert.deepStrictEqual([r.path, r.oldPath, r.hunks.length], ["renamed", "old", 0])
    assert.deepStrictEqual([img.path, img.newPath, img.binary], ["img.png", null, true])
    assert.strictEqual(nth(nth(parseDiff(patch.slice(0, patch.indexOf("+TWO")))).hunks).lines.length, 2)
  })

  test("reads quoted paths and conflicts", () => {
    assert.strictEqual(unquote('"a/caf\\303\\251 \\"x\\"\\ty"'), 'a/café "x"\ty')
    assert.strictEqual(
      first('diff --git "a/caf\\303\\251" "b/caf\\303\\251"\n--- "a/caf\\303\\251"\n+++ "b/caf\\303\\251"\n@@ -1 +1 @@\n-a\n+b\n').path,
      "café",
    )
    const c = first("diff --cc both\nindex 1,2..3\n--- a/both\n+++ b/both\n@@@ -1,1 -1,1 +1,5 @@@\n++<<<<<<< ours\n +a\n++=======\n+ b\n++>>>>>>> theirs\n")
    assert.deepStrictEqual([c.combined, c.path, c.raw.length], [true, "both", 6])
  })
})

describe("highlight", () => {
  test("a file's language, by extension or name", () => {
    for (const [path, want] of [
      ["app/src/components/Changes.tsx", "tsx"],
      ["server/src/main.rs", "rust"],
      ["Dockerfile", "docker"],
      ["deploy/Dockerfile.dev", "docker"],
      ["server/Cargo.lock", "toml"],
      ["README.MD", "markdown"],
      [".env.local", "dotenv"],
      ["LICENSE", null],
      ["photo.png", null],
      [".gitignore", null],
    ] as const)
      assert.strictEqual(langFor(path), want, path)
  })

  test("each hunk's old and new sides, and where each line is in them", () => {
    const f = first(
      "diff --git a/a.ts b/a.ts\n--- a/a.ts\n+++ b/a.ts\n@@ -1,3 +1,3 @@\n const a = 1;\n-let b = 2;\n+const b = 2;\n export { a };\n@@ -9 +9 @@\n-x\n+y\n",
    )
    const s = sidesOf(f)
    assert.deepStrictEqual(s.texts, ["const a = 1;\nlet b = 2;\nexport { a };", "const a = 1;\nconst b = 2;\nexport { a };", "x", "y"])
    assert.deepStrictEqual(s.at, [
      [
        [1, 0],
        [0, 1],
        [1, 1],
        [1, 2],
      ],
      [
        [2, 0],
        [3, 0],
      ],
    ])
    assert.strictEqual(sidesOf(f), s)
  })

  test("files that aren't highlighted: no language, binary, or too big", () => {
    const big = first(
      `diff --git a/a.ts b/a.ts\n--- a/a.ts\n+++ b/a.ts\n@@ -0,0 +1,${MAX_LINES + 1} @@\n${Array.from({ length: MAX_LINES + 1 }, (_, i) => `+line ${i}`).join("\n")}\n`,
    )
    assert.strictEqual(highlightable(big), null)
    assert.strictEqual(highlightable(first("diff --git a/a.ts b/a.ts\nBinary files a/a.ts and b/a.ts differ\n")), null)
    assert.strictEqual(highlightable(first("diff --git a/notes b/notes\n--- a/notes\n+++ b/notes\n@@ -1 +1 @@\n-a\n+b\n")), null)
    assert.strictEqual(highlightable(first("diff --git a/a.ts b/a.ts\n--- a/a.ts\n+++ b/a.ts\n@@ -1 +1 @@\n-a\n+b\n")), "typescript")
  })
})

describe("lineComments", () => {
  const file = first(
    "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1,4 +1,4 @@ function f() {\n one\n-two\n+TWO\n three\n four\n@@ -10,3 +10,2 @@\n ten\n-eleven\n twelve\n",
  )
  const src = { key: "unstaged", label: "unstaged changes" }

  beforeEach(() => clearReview("h", "t"))

  test("a comment's lines: numbered in the new file, or the old one when they were all removed", () => {
    const c = commentLines(file, src, at(0, 1, 2, 3))
    assert.deepStrictEqual(c, {
      where: "unstaged",
      source: "unstaged changes",
      path: "src/a.ts",
      side: "new",
      start: 2,
      end: 3,
      at: { side: "new", line: 3 },
      lines: ["-two", "+TWO", " three"],
    })
    assert.strictEqual(lineRange(c), "lines 2–3")
    const removed = commentLines(file, src, at(1, 1))
    assert.deepStrictEqual([removed.side, removed.start, removed.end, removed.at], ["old", 11, 11, { side: "old", line: 11 }])
    assert.strictEqual(lineRange(removed), "removed line 11")
    assert.strictEqual(picked(file, src, []), null)
  })

  test("lines across hunks have the next hunk's header between them", () => {
    const c = commentLines(file, src, [...at(0, 4), ...at(1, 0, 1)])
    assert.deepStrictEqual(c.lines, [" four", "@@ -10,3 +10,2 @@", " ten", "-eleven"])
    assert.deepStrictEqual([c.start, c.end, c.at], [4, 10, { side: "old", line: 11 }])
  })

  test("the message for the agent: each comment's file, lines, diff and note, in one", () => {
    const msg = reviewMessage([
      { ...commentLines(file, src, at(0, 1, 2)), id: "a", note: "Why upper case?" },
      { ...commentLines(file, { key: "commit:abc", label: "commit abc12345" }, at(1, 1)), id: "b", note: "  Keep this one.\n" },
    ])
    assert.strictEqual(
      msg,
      "2 comments on the diff:\n\n**src/a.ts**, line 2 (unstaged changes):\n```diff\n-two\n+TWO\n```\nWhy upper case?\n\n**src/a.ts**, removed line 11 (commit abc12345):\n```diff\n-eleven\n```\nKeep this one.",
    )
    assert.strictEqual(withComments("  Please fix these.  ", []), "Please fix these.")
    assert.match(
      withComments("Please fix these.", [{ ...commentLines(file, src, at(0, 1)), id: "a", note: "x" }]),
      /^Please fix these\.\n\nA comment on the diff:\n\n\*\*src/,
    )
  })

  test("a fence longer than the backticks in the lines", () => {
    const md = first("diff --git a/r.md b/r.md\n--- a/r.md\n+++ b/r.md\n@@ -1 +1 @@\n-```sh\n+````sh\n")
    assert.match(reviewMessage([{ ...commentLines(md, src, at(0, 0, 1)), id: "a", note: "n" }]), /^`{5}diff\n-```sh\n\+````sh\n`{5}\nn$/m)
  })

  test("drafts: opened once per line, saved with a note, edited in place, kept in localStorage", () => {
    const d = openDraft("h", "t", commentLines(file, src, at(0, 2)))
    assert.strictEqual(openDraft("h", "t", commentLines(file, src, at(0, 1, 2))), d)
    assert.strictEqual(getReview("h", "t").drafts.length, 1)
    assert.deepStrictEqual(getReview("h", "t").drafts[0]?.lines, ["-two", "+TWO"])
    assert.strictEqual(saveDraft("h", "t", d), false)
    setDraftNote("h", "t", d, " Upper case? ")
    assert.include(store.get("ia.review.h:t") ?? "", '"note":" Upper case? "')
    assert.strictEqual(saveDraft("h", "t", d), true)
    let r = getReview("h", "t")
    assert.deepStrictEqual([r.drafts.length, r.comments.length, r.comments[0]?.note], [0, 1, "Upper case?"])
    const id = r.comments[0]?.id ?? ""
    const e = editComment("h", "t", id) ?? ""
    assert.strictEqual(editComment("h", "t", id), e)
    setDraftNote("h", "t", e, "Lower case.")
    saveDraft("h", "t", e)
    r = getReview("h", "t")
    assert.deepStrictEqual(
      r.comments.map((c) => [c.id, c.note]),
      [[id, "Lower case."]],
    )
    editComment("h", "t", id)
    removeComments("h", "t", [id])
    assert.deepStrictEqual(getReview("h", "t"), { comments: [], drafts: [] })
    assert.strictEqual(store.has("ia.review.h:t"), false)
  })
})
