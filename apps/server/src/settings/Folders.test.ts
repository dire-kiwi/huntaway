import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem } from "effect"
import { tempDir, TestBoard } from "@huntaway/testing"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { expandTilde, Folders, parentOf } from "./Folders.ts"

describe("Folders", () => {
  it.effect("lists sorted subfolders, handles missing/home/relative paths, and expands ~ / parents", () =>
    Effect.gen(function* () {
      const [fs, folders, dir, home] = [yield* FileSystem.FileSystem, yield* Folders, yield* tempDir, (yield* ServerConfig).home]
      for (const sub of ["b", "A", ".hidden", "repo/.git"]) yield* fs.makeDirectory(`${dir}/${sub}`, { recursive: true })
      yield* fs.writeFileString(`${dir}/file.txt`, "x")
      const listing = yield* folders.list(dir)
      assert.deepStrictEqual(
        listing.entries.map((e) => [e.name, e.is_git, e.hidden]),
        [
          [".hidden", false, true],
          ["A", false, false],
          ["b", false, false],
          ["repo", true, false],
        ],
      )
      assert.deepStrictEqual(
        [listing.path, listing.exists, listing.is_git, listing.parent, listing.entries[3]?.path],
        [dir, true, false, parentOf(dir), `${dir}/repo`],
      )
      assert.deepStrictEqual(yield* folders.list("/nowhere/at/all"), {
        path: "/nowhere/at/all",
        parent: "/nowhere/at",
        exists: false,
        is_git: false,
        entries: [],
      })
      for (const arg of [undefined, "  ", "~"]) assert.strictEqual((yield* folders.list(arg)).path, home)
      assert.strictEqual((yield* Effect.flip(folders.list("no/such/folder"))).field, "path")
      assert.deepStrictEqual([expandTilde(" ~/src ", "/home/me"), expandTilde("~work", "/home/me")], ["/home/me/src", "~work"])
      assert.deepStrictEqual(["/", "", "/a", "/a/b/", "a"].map(parentOf), [null, null, "/", "/a", ""])
    }).pipe(Effect.scoped, Effect.provide(TestBoard())),
  )
})
