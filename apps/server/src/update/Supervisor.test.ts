import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Context, Effect, FileSystem, Layer } from "effect"
import type { Scope } from "effect"
import { tempDir } from "@huntaway/testing"
import { spawnSync } from "node:child_process"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { NOT_SUPERVISED, restartArgs, restartScript, Supervisor } from "./Supervisor.ts"

const live = <A>(name: string, f: () => Generator<Effect.Effect<unknown, object | string, FileSystem.FileSystem | Scope.Scope>, A, never>) =>
  it.live(name, () => Effect.gen(f).pipe(Effect.scoped, Effect.provide(NodeServices.layer)))

describe("the restart file", () => {
  live("sources back to the same program, arguments and variables", function* () {
    const dir = yield* tempDir
    const args = ["serve", "--name", 'it\'s "mine" $HOME `x` 100%', "--data-dir", "/a b/c", ""]
    const script = restartScript("/opt/it's/huntaway", args, [["HUNTAWAY_BUNDLED_SERVER", "/a'b/$c"]])
    yield* Effect.flatMap(FileSystem.FileSystem, (fs) => fs.writeFileString(`${dir}/next`, script))
    const r = spawnSync("sh", ["-c", `. "$1"; printf '%s\\n' "$next" "$HUNTAWAY_BUNDLED_SERVER" "$#" "$@"`, "sh", `${dir}/next`], { encoding: "utf8" })
    assert.deepStrictEqual(r.stdout.split("\n").slice(0, -1), ["/opt/it's/huntaway", "/a'b/$c", String(args.length), ...args])
  })
  it("a restart keeps every argument (no one-shot flags today)", () => {
    assert.deepStrictEqual(restartArgs(["serve", "--port", "7879", "--demo"]), ["serve", "--port", "7879", "--demo"])
  })
  live("a server the launcher didn't start can't exec", function* () {
    const ctx = yield* Layer.build(Supervisor.layer.pipe(Layer.provideMerge(ServerConfig.layerTest({ dataDir: yield* tempDir }))))
    const sup = Context.get(ctx, Supervisor)
    assert.deepStrictEqual([sup.pid, (yield* Effect.flip(sup.exec("/bin/true", [], []))).message], [null, `failed to exec /bin/true: ${NOT_SUPERVISED}`])
  })
})
