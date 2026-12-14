import { assert, it as test } from "@effect/vitest"
import { pieces, splitLines } from "../../../src/components/code/lines"
import { ancestors, buildTree, filesAsked, findFiles, rows } from "../../../src/components/code/tree"

const PATHS = ["README.md", "src/a/b/deep.ts", "src/main.ts", "src/util/x.ts", "src/util/y.ts", "web/src/App.tsx", "web/package.json", "Cargo.toml"]
const fmt = (r: ReturnType<typeof rows>[number]) =>
  `${"  ".repeat(r.depth)}${r.kind === "folder" ? (r.open ? "v " : "> ") : ""}${r.name}${r.ignored ? " *" : ""}`
const shown = (open: ReadonlyArray<string>, root: string | null = null) => rows(buildTree(PATHS, root), new Set(open)).map(fmt)

test("the tree: folders first, by name, a folder of one folder on one row", () => {
  assert.deepStrictEqual(shown([]), ["> src", "> web", "Cargo.toml", "README.md"])
  assert.deepStrictEqual(shown(["src"]), ["v src", "  > a/b", "  > util", "  main.ts", "> web", "Cargo.toml", "README.md"])
  assert.deepStrictEqual(shown(["src", "src/a/b"]).slice(0, 3), ["v src", "  v a/b", "    deep.ts"])
  assert.deepStrictEqual(shown(["web/src"], "web/"), ["v src", "  App.tsx", "package.json"])
  assert.deepStrictEqual(ancestors("src/a/b/deep.ts"), ["src", "src/a", "src/a/b"])
  assert.deepStrictEqual(ancestors("README.md"), [])
})

test("what git ignores, when shown: its folders (their contents once listed) and files, marked", () => {
  const tree = buildTree(PATHS, null, [".env", "dist/", "dist/out.js", "dist/sub/", "src/gen.ts"])
  const withIgnored = (open: ReadonlyArray<string>) => rows(tree, new Set(open), new Set([".env", "dist/out.js", "src/gen.ts"])).map(fmt)
  assert.deepStrictEqual(withIgnored([]), ["> dist *", "> src", "> web", ".env *", "Cargo.toml", "README.md"])
  assert.deepStrictEqual(withIgnored(["dist"]).slice(0, 3), ["v dist *", "  > sub *", "  out.js *"])
  assert.deepStrictEqual(withIgnored(["src"]).slice(1, 6), ["v src", "  > a/b", "  > util", "  gen.ts *", "  main.ts"])
  assert.deepStrictEqual(
    rows(buildTree([], null, ["node_modules/", "node_modules/pkg/"]), new Set(["node_modules"])).map((r) => r.name),
    ["node_modules", "pkg"],
  )
  assert.deepStrictEqual(filesAsked(true, new Set(["src", "dist/sub", "dist"])), { ignored: true, open: ["dist", "dist/sub", "src"] })
  assert.deepStrictEqual(filesAsked(false, new Set(["dist"])), {})
})

test("the finder: in the name first, then across folders, then scattered", () => {
  assert.deepStrictEqual(findFiles(PATHS, "main"), ["src/main.ts"])
  assert.deepStrictEqual(findFiles(PATHS, "x.ts").slice(0, 1), ["src/util/x.ts"])
  assert.deepStrictEqual(findFiles(PATHS, "utilx"), ["src/util/x.ts"])
  assert.deepStrictEqual(findFiles(PATHS, "src app"), ["web/src/App.tsx"])
  assert.deepStrictEqual(findFiles(PATHS, "TS").slice(0, 2), ["src/main.ts", "src/util/x.ts"])
  assert.deepStrictEqual(findFiles(PATHS, ""), [])
  assert.deepStrictEqual(findFiles(PATHS, "zzz"), [])
})

test("a line's pieces: its runs, cut at the symbol's uses", () => {
  const text = "const foo = foo2(foo)"
  const p = pieces(
    text,
    [
      [6, 1],
      [6, 0],
      [9, 2],
    ],
    "foo",
  )
  assert.deepStrictEqual(
    p.map((x) => [x.text, x.style, x.mark]),
    [
      ["const ", 1, false],
      ["foo", 0, true],
      [" = ", 0, false],
      ["foo2(", 2, false],
      ["foo", 2, true],
      [")", 2, false],
    ],
  )
  assert.strictEqual(p.map((x) => x.text).join(""), text)
  assert.deepStrictEqual(
    pieces("a b", undefined, null).map((x) => [x.text, x.style, x.mark]),
    [["a b", 0, false]],
  )
  assert.deepStrictEqual(
    pieces("abcdef", [[3, 4]], null).map((x) => [x.text, x.style]),
    [
      ["abc", 4],
      ["def", 0],
    ],
  )
  assert.deepStrictEqual(pieces("", undefined, "x"), [])
  assert.deepStrictEqual([splitLines("a\r\nb\n"), splitLines(""), splitLines("a\n\n")], [["a", "b"], [""], ["a", ""]])
})
