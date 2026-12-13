import { assert, describe, it } from "@effect/vitest"
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { setImmediate } from "node:timers/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import * as NodeServices from "@effect/platform-node/NodeServices"
import { ConfigProvider, Effect, Fiber, Layer, Stream } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { alive } from "../boot/shells.ts"
import { Desktop } from "./Desktop.ts"
import type { DesktopShape } from "./Desktop.ts"
import { WATCHDOG, cantListen, forwardedAt, isTailcatAddress, makeForwards } from "./forwards.ts"

const script = (dir: string, name: string, body: string) => {
  const file = join(dir, name)
  writeFileSync(file, `#!/bin/sh\n${body}\n`)
  chmodSync(file, 0o755)
  return file
}

const [BOARD, OLD, NEW, SLOW] = ["http://127.0.0.1:7999", "tcAAAAAAAAAAoldshare", "tcBBBBBBBBBBnewshare", "tcSSSSSSSSSSslowshare"]

const tempDir = Effect.acquireRelease(
  Effect.sync(() => mkdtempSync(join(tmpdir(), "huntaway-forwards-"))),
  (dir) => Effect.sync(() => rmSync(dir, { recursive: true, force: true })),
)

const fakeTailcat = Effect.map(tempDir, (dir) => {
  const bin = script(
    dir,
    "tailcat",
    `echo "$2" >> "${dir}/starts"
case "$2" in ${OLD}) p=40001;; ${NEW}) p=40002;; *) p=40003;; esac
if [ "$2" = ${SLOW} ]; then
  trap 'echo "# forwarding 127.0.0.1:40009 -> remote localhost:$3" >&2' USR1
  echo $$ > "${dir}/$2.pid.new" && mv "${dir}/$2.pid.new" "${dir}/$2.pid"
  while :; do sleep 60 & wait $!; done
fi
echo $$ > "${dir}/$2.pid.new" && mv "${dir}/$2.pid.new" "${dir}/$2.pid"
echo "# forwarding 127.0.0.1:$p -> remote localhost:$3" >&2
exec sleep 60`,
  )
  const pidFile = (a: string) => join(dir, `${a}.pid`)
  const pid = (a: string) => {
    const read = Number(readFileSync(pidFile(a), "utf8"))
    return Number.isInteger(read) && read > 0 ? read : assert.fail(`${pidFile(a)} has no pid`)
  }
  return {
    bin,
    pid,
    started: (a: string) =>
      Effect.gen(function* () {
        for (let i = 0; i < 100_000 && !existsSync(pidFile(a)); i++) yield* Effect.promise(() => setImmediate())
        return existsSync(pidFile(a)) ? pid(a) : assert.fail(`${a}'s tailcat never started`)
      }),
    starts: () => readFileSync(join(dir, "starts"), "utf8").split("\n").filter(Boolean),
  }
})

const withForwards = <A>(desktop: Partial<DesktopShape>, tailcat: string | null, body: (forwards: Effect.Success<typeof makeForwards>) => Effect.Effect<A>) =>
  Effect.flatMap(makeForwards, body).pipe(
    Effect.scoped,
    Effect.provide(
      Layer.mergeAll(
        Desktop.layerTest({ dataDir: "/nonexistent", port: 1, ...desktop }),
        ConfigProvider.layer(ConfigProvider.fromUnknown(tailcat === null ? {} : { HUNTAWAY_TAILCAT: tailcat })),
      ).pipe(Layer.provideMerge(NodeServices.layer)),
    ),
  )

const withTestTailcat = <A>(body: (t: Effect.Success<typeof fakeTailcat>, f: Effect.Success<typeof makeForwards>) => Effect.Effect<A>) =>
  Effect.scoped(Effect.flatMap(fakeTailcat, (t) => withForwards({}, t.bin, (f) => body(t, f))))

describe("tailcat forwards", () => {
  it("reads where `tailcat forward` listens", () => {
    assert.strictEqual(forwardedAt("# forwarding 127.0.0.1:43265 -> remote localhost:38701"), "127.0.0.1:43265")
    assert.strictEqual(forwardedAt("# forwarding [::1]:4000 -> remote localhost:5173\n"), "[::1]:4000")
    assert.strictEqual(forwardedAt("# forwarding 0.0.0.0:43265 -> remote localhost:38701"), null)
    assert.strictEqual(forwardedAt("# Selected bootstrap relay region 302, San Francisco"), null)
  })

  it("takes only a tailcat address", () => {
    assert.isTrue(isTailcatAddress("tcpGFwWCAniKgNj2aLQJuWpphvNUSmQTqXbMLTVzlyKCcZcvVLe2FrWCB7I0Fi3U-Xl0CPqztpAmC_8"))
    for (const bad of ["--help", "tc", "tc abc defghijk", "example.com", 42, null]) assert.isFalse(isTailcatAddress(bad), String(bad))
  })

  it.effect("says tailcat isn't installed when there's none", () =>
    withForwards({}, "no-such-tailcat-here", (f) =>
      Effect.map(f.forward(BOARD, "tcpGFwWCAniKgNj2aLQJuWpph", 5173), (a) =>
        assert.deepStrictEqual(a, { error: "tailcat isn't installed on this computer (looked for no-such-tailcat-here): see https://tailscale.com/tailcat" }),
      ),
    ),
  )

  it.effect("a packaged app finds tailcat on its login shell's PATH, as a terminal would", () =>
    Effect.scoped(
      Effect.flatMap(tempDir, (dir) => {
        const bin = join(dir, "bin")
        mkdirSync(bin)
        script(bin, "tailcat", 'echo "# forwarding 127.0.0.1:43265 -> remote localhost:$3" >&2\nexec sleep 60')
        const shell = script(dir, "login-shell", `PATH=${bin}:/usr/bin:/bin; export PATH; exec /bin/sh -c "$2"`)
        return withForwards({ isPackaged: true, loginShell: shell, path: "/usr/bin:/bin" }, null, (f) =>
          Effect.map(f.forward(BOARD, "tcpGFwWCAniKgNj2aLQJuWpph", 5173), (a) => assert.deepStrictEqual(a, { url: "http://127.0.0.1:43265/" })),
        )
      }),
    ),
  )

  it("tells a local port tailcat can't have from its other errors", () => {
    assert.isTrue(cantListen("listen on 127.0.0.1:4592: listen tcp 127.0.0.1:4592: bind: address already in use"))
    assert.isTrue(cantListen("listen on 127.0.0.1:80: listen tcp 127.0.0.1:80: bind: permission denied"))
    assert.isFalse(cantListen("invalid tailcat address"))
  })

  it.effect("forwards to the same port here, or to a free one when that's taken", () =>
    Effect.scoped(
      Effect.flatMap(tempDir, (dir) => {
        const bin = script(
          dir,
          "tailcat",
          `echo "$3" >> "${dir}/asked"\nlocal=\${3%%:*}\nif [ "$local" = 4592 ]; then echo "listen on 127.0.0.1:4592: listen tcp 127.0.0.1:4592: bind: address already in use" >&2; exit 1; fi\n[ "$local" = 0 ] && local=43265\necho "# forwarding 127.0.0.1:$local -> remote localhost:\${3#*:}" >&2\nexec sleep 60`,
        )
        return withForwards({}, bin, (f) =>
          Effect.gen(function* () {
            assert.deepStrictEqual(yield* f.forward(BOARD, OLD, 4391, "host-1"), { url: "http://127.0.0.1:4391/" })
            assert.deepStrictEqual(yield* f.forward(BOARD, NEW, 4592, "host-1"), { url: "http://127.0.0.1:43265/" })
            assert.deepStrictEqual(readFileSync(join(dir, "asked"), "utf8").trim().split("\n"), ["4391:4391", "4592:4592", "0:4592"])
          }),
        )
      }),
    ),
  )

  it.effect("a new share of a host's port stops the forward of its last one", () =>
    withTestTailcat((t, f) =>
      Effect.gen(function* () {
        assert.deepStrictEqual(yield* f.forward(BOARD, OLD, 5173, "host-1"), { url: "http://127.0.0.1:40001/" })
        const old = t.pid(OLD)
        assert.deepStrictEqual(yield* f.forward(BOARD, OLD, 5173, "host-1"), { url: "http://127.0.0.1:40001/" })
        assert.strictEqual(t.pid(OLD), old)
        assert.deepStrictEqual(yield* f.forward(BOARD, NEW, 5173, "host-1"), { url: "http://127.0.0.1:40002/" })
        assert.isFalse(alive(old))
        assert.isTrue(alive(t.pid(NEW)))
      }),
    ),
  )

  it.effect("another host's port, or another board's, is another forward", () =>
    withTestTailcat((t, f) =>
      Effect.gen(function* () {
        assert.deepStrictEqual(yield* f.forward(BOARD, OLD, 5173, "host-1"), { url: "http://127.0.0.1:40001/" })
        assert.deepStrictEqual(yield* f.forward(BOARD, NEW, 5173, "host-2"), { url: "http://127.0.0.1:40002/" })
        assert.deepStrictEqual(yield* f.forward("http://127.0.0.1:8000", "tcCCCCCCCCCCthird", 5173, "host-1"), { url: "http://127.0.0.1:40003/" })
        for (const a of [OLD, NEW, "tcCCCCCCCCCCthird"]) assert.isTrue(alive(t.pid(a)), a)
        assert.deepStrictEqual(yield* f.forward(BOARD, "tcDDDDDDDDDDnohost", 5173), { url: "http://127.0.0.1:40003/" })
        assert.isTrue(alive(t.pid(OLD)))
        assert.deepStrictEqual(yield* f.forward(BOARD, 5173, 5173, "host-1"), { error: "That isn't a tailcat address." })
        assert.deepStrictEqual(yield* f.forward(BOARD, NEW, 5173, ""), { error: "That isn't a host." })
      }),
    ),
  )

  it.effect("the forwards stop with the app", () =>
    Effect.scoped(
      Effect.flatMap(fakeTailcat, (t) =>
        Effect.gen(function* () {
          yield* withForwards({}, t.bin, (f) => f.forward(BOARD, OLD, 5173, "host-1"))
          assert.isFalse(alive(t.pid(OLD)))
        }),
      ),
    ),
  )

  it.effect("a slow forward doesn't hold up another's, and two asks of one start one tailcat", () =>
    withTestTailcat((t, f) =>
      Effect.gen(function* () {
        const first = yield* Effect.forkChild(f.forward(BOARD, SLOW, 5173, "host-1"))
        const second = yield* Effect.forkChild(f.forward(BOARD, SLOW, 5173, "host-1"))
        const pid = yield* t.started(SLOW)
        assert.deepStrictEqual(yield* f.forward(BOARD, OLD, 5174, "host-1"), { url: "http://127.0.0.1:40001/" })
        assert.deepStrictEqual(yield* f.forward(BOARD, NEW, 5173, "host-2"), { url: "http://127.0.0.1:40002/" })
        process.kill(pid, "SIGUSR1")
        assert.deepStrictEqual(yield* Fiber.join(first), { url: "http://127.0.0.1:40009/" })
        assert.deepStrictEqual(yield* Fiber.join(second), { url: "http://127.0.0.1:40009/" })
        assert.deepStrictEqual(
          t.starts().filter((a) => a === SLOW),
          [SLOW],
        )
      }),
    ),
  )

  it.effect("the watchdog kills its command once the app's end of its stdin closes, as when the app crashes", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
        const child = yield* spawner.spawn(
          ChildProcess.make("bash", ["-c", WATCHDOG, "huntaway-tailcat", "sleep", "60"], { detached: true, stdin: { stream: Stream.empty } }),
        )
        assert.include(String((yield* Effect.flip(child.exitCode)).cause), "SIGKILL")
      }),
    ).pipe(Effect.provide(NodeServices.layer)),
  )
})
