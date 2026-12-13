import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Context, Effect, FileSystem, Layer } from "effect"
import type { Scope } from "effect"
import { tempDir, TestBoard } from "@huntaway/testing"
import { spawnSync } from "node:child_process"
import type { ServerConfigShape } from "../platform/ServerConfig.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { Restarts } from "./Restarts.ts"
import { install, keptEnv, Service, serviceOf, thisServer, unitName, unitText } from "./Service.ts"
import type { Spec } from "./Service.ts"
import { Supervisor } from "./Supervisor.ts"
import { Systemd } from "./Systemd.ts"
import type { CtlResult } from "./Systemd.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)
const has = (a: string, b: string, m?: string) => assert.include(a, b, m)
const BASE_SPEC: Spec = {
  exe: "/opt/huntaway/huntaway",
  args: ["serve", "--host", "127.0.0.1", "--port", "7878"],
  env: [["HUNTAWAY_RELEASE_UPDATES", "dire-kiwi/huntaway"]],
  shell: "/bin/bash",
  cwd: "/home/me",
  port: 7878,
}
const spec = (more: Partial<Spec> = {}): Spec => ({ ...BASE_SPEC, ...more })
const text = (s: Spec) => {
  const t = unitText(s)
  return "text" in t ? t.text : assert.fail(t.refused)
}

type HostOpts = {
  readonly booted?: boolean
  readonly lingering?: boolean
  readonly cgroup?: string
  readonly answer?: (p: string, args: ReadonlyArray<string>) => CtlResult
}
const host = (opts: HostOpts = {}, config: Partial<ServerConfigShape> = {}) =>
  Effect.gen(function* () {
    const calls: Array<string> = []
    const sd = {
      booted: opts.booted ?? true,
      lingering: opts.lingering ?? false,
      ...(opts.cgroup === undefined ? {} : { cgroup: opts.cgroup }),
      ...(opts.answer === undefined ? {} : { answer: opts.answer }),
      called: (l: string) => void calls.push(l),
    }
    const layer = Layer.fresh(Service.layer).pipe(
      Layer.provideMerge(Layer.fresh(Restarts.layer)),
      Layer.provideMerge(
        Layer.mergeAll(
          Supervisor.layerTest(() => Effect.void),
          Systemd.layerTest(sd),
        ),
      ),
      Layer.provideMerge(TestBoard({ port: 7878, ...config })),
    )
    const context = yield* Layer.build(layer)
    return {
      service: Context.get(context, Service),
      calls,
      configHome: Context.get(context, ServerConfig).configHome,
      run: <A, E>(eff: Effect.Effect<A, E, ServerConfig | Systemd | FileSystem.FileSystem>) => Effect.provideContext(eff, context),
    }
  })
const live = <A>(name: string, f: () => Generator<Effect.Effect<unknown, object | string | void, FileSystem.FileSystem | Scope.Scope>, A, never>) =>
  it.live(name, () => Effect.gen(f).pipe(Effect.scoped, Effect.provide(NodeServices.layer)), 30_000)

describe("the unit", () => {
  it("unit_names_go_by_port", () => eq([unitName(7878), unitName(7900)], ["huntaway-7878.service", "huntaway-7900.service"]))
  it("service_of_reads_the_unit_from_the_cgroup", () => {
    eq(serviceOf("0::/user.slice/user-1000.slice/user@1000.service/app.slice/huntaway-7878.service\n"), { unit: "huntaway-7878.service", user: true })
    eq(serviceOf("0::/system.slice/huntaway.service\n"), { unit: "huntaway.service", user: false })
    eq(serviceOf("12:pids:/x\n1:name=systemd:/user.slice/user-1000.slice/user@1000.service/huntaway-7900.service\n"), {
      unit: "huntaway-7900.service",
      user: true,
    })
    for (const cg of [
      "0::/user.slice/user-1000.slice/session-254.scope\n",
      "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-foot-1.scope\n",
      "",
    ])
      is(serviceOf(cg), null)
  })
  it("kept_env_keeps_the_servers_settings_not_one_starts", () => {
    const env = Object.entries({
      HUNTAWAY_RELEASE_UPDATES: "o/r",
      HUNTAWAY_DATA_DIR: "/d",
      HUNTAWAY_RESTART_FILE: "/tmp/x/next",
      HUNTAWAY_BUNDLED_SERVER: "/a",
      HUNTAWAY_DESKTOP_SHELL: "1",
      HUNTAWAY_SKIP_DB_BACKUP_ONCE: "1",
      HUNTAWAY_EXE: "/x/huntaway",
      PATH: "/bin",
    })
    eq(Object.fromEntries(keptEnv(env)), { HUNTAWAY_DATA_DIR: "/d", HUNTAWAY_RELEASE_UPDATES: "o/r" })
    eq(
      keptEnv(env).map(([k]) => k),
      ["HUNTAWAY_DATA_DIR", "HUNTAWAY_RELEASE_UPDATES"],
    )
  })
  it("unit_text_quotes_for_systemd_and_the_shell", () => {
    const t = text(
      spec({ exe: "/home/a b/it's/huntaway", args: ["serve", "--name", 'my "box" 100%', "--data-dir", "/d/$HOME"], env: [["HUNTAWAY_TOKEN", 'a"b%c$d\\e']] }),
    )
    for (const re of [
      /^KillMode=process$/m,
      /^WantedBy=default\.target$/m,
      /^Restart=on-failure$/m,
      /^RestartSec=5$/m,
      /^Environment="HUNTAWAY_TOKEN=a\\"b%%c\$d\\\\e"$/m,
    ])
      assert.match(t, re)
    is(
      t.split("\n").find((l) => l.startsWith("ExecStart=")),
      `ExecStart="/bin/bash" -lc "exec '/home/a b/it'\\\\''s/huntaway' 'serve' '--name' 'my \\"box\\" 100%%' '--data-dir' '/d/$$HOME'"`,
    )
    const refused = unitText(spec({ args: ["serve", "--name", "a\nb"] }))
    has("refused" in refused ? refused.refused : "", "can't go in a unit file")
  })
  it("the_unit_runs_in_the_folder_the_server_was_started_in", () => {
    assert.match(text(spec({ args: ["serve", "--data-dir", "board"], cwd: "/home/me/hosts/100% a" })), /^WorkingDirectory=-\/home\/me\/hosts\/100%% a$/m)
  })
})

describe("installing", () => {
  live("install_writes_and_enables_the_unit_and_turns_lingering_on", function* () {
    const [fs, { run, calls, configHome }] = [yield* FileSystem.FileSystem, yield* host()]
    const said: Array<string> = []
    const st = yield* run(install(spec(), (l) => Effect.sync(() => said.push(l))))
    const path = `${configHome}/systemd/user/huntaway-7878.service`
    eq([st.path, st.installed, (yield* fs.stat(path)).mode & 0o777], [path, true, 0o600])
    assert.match(yield* fs.readFileString(path), /exec '\/opt\/huntaway\/huntaway' 'serve' '--host' '127\.0\.0\.1' '--port' '7878'/)
    eq(calls, ["loginctl enable-linger", "systemctl --user daemon-reload", "systemctl --user enable huntaway-7878.service"])
    assert.isTrue(said[0]?.startsWith("wrote "))
  })
  live("install_says_when_lingering_cant_be_turned_on_and_carries_on", function* () {
    const { run, calls } = yield* host({ answer: (p) => (p === "loginctl" ? { success: false, out: "Access denied" } : { success: true, out: "" }) })
    const said: Array<string> = []
    yield* run(install(spec(), (l) => Effect.sync(() => said.push(l))))
    assert.isTrue(
      said.some((l) => l.includes("Access denied") && l.includes("sudo loginctl enable-linger")),
      said.join("\n"),
    )
    assert.include(calls, "systemctl --user enable huntaway-7878.service")
  })
  live("install_fails_with_systemctls_error", function* () {
    const { run } = yield* host({
      lingering: true,
      answer: (_, args) => (args.includes("enable") ? { success: false, out: "it failed" } : { success: true, out: "" }),
    })
    is((yield* Effect.flip(run(install(spec(), () => Effect.void)))).reason, "systemctl --user enable huntaway-7878.service failed: it failed")
  })
  live("status_is_none_without_systemd_or_from_the_desktop_app", function* () {
    assert.isNull(yield* (yield* host({ booted: false })).service.status)
    assert.isNotNull(yield* (yield* host()).service.status)
    assert.isNull(yield* (yield* host({}, { desktopVersion: "0.5.0" })).service.status)
    assert.isNull(yield* (yield* host({}, { port: 0 })).service.status)
  })
  live("status_says_whether_the_unit_is_installed_and_enabled", function* () {
    const [fs, { service, run, configHome }] = [yield* FileSystem.FileSystem, yield* host({}, { port: 7900 })]
    let st = yield* service.status
    eq([st?.unit, st?.installed, st?.enabled, st?.running], ["huntaway-7900.service", false, false, false])
    yield* run(install(spec({ port: 7900 }), () => Effect.void))
    const wants = `${configHome}/systemd/user/default.target.wants`
    yield* fs.makeDirectory(wants, { recursive: true })
    yield* fs.symlink(`${configHome}/systemd/user/huntaway-7900.service`, `${wants}/huntaway-7900.service`)
    st = yield* service.status
    eq([st?.installed, st?.enabled], [true, true])
  })
  live("a server running as its unit says so, and one run by another says which", function* () {
    const user = yield* (yield* host({ cgroup: "0::/user.slice/user-1000.slice/user@1000.service/app.slice/huntaway-7878.service\n" })).service.status
    const other = yield* (yield* host({ cgroup: "0::/system.slice/other.service\n" })).service.status
    eq([user?.running, user?.other, other?.other], [true, null, "other.service (system)"])
  })
  live("install_and_switch_needs_bin_huntaway", function* () {
    const e = yield* Effect.flip((yield* host()).service.installAndSwitch)
    has(e._tag === "Unavailable" ? e.reason : e._tag, "wasn't started by bin/huntaway")
  })
})

const configOf = (args: ReadonlyArray<string>, more: Partial<ServerConfigShape> = {}) =>
  Effect.gen(function* () {
    const layer = TestBoard({ dataDir: yield* tempDir, args, cwd: "/home/me/hosts/a", huntawayEnv: [["HUNTAWAY_DATA_DIR", "board"]], ...more })
    return Context.get(yield* Layer.build(layer), ServerConfig)
  })

describe("the server's own unit", () => {
  live("this_server_runs_on_the_port_it_has", function* () {
    const s = thisServer(yield* configOf(["serve", "--host", "127.0.0.1", "--port", "0"]), "/x/huntaway", 7900)
    eq(s.args, ["serve", "--host", "127.0.0.1", "--port", "7900"])
    eq([s.port, s.cwd, s.exe], [7900, "/home/me/hosts/a", "/x/huntaway"])
    eq(s.env, [["HUNTAWAY_DATA_DIR", "board"]])
    assert.match(text(s), /^WorkingDirectory=-\/home\/me\/hosts\/a$/m)
  })
  live("this_server_names_serve_for_a_server_started_without_arguments", function* () {
    eq(thisServer(yield* configOf([]), "/x", 7878).args, ["serve", "--port", "7878"])
    eq(thisServer(yield* configOf(["--port=7000"]), "/x", 7878).args, ["serve", "--port", "7878"])
  })
  live("names the release the host was installed as, not the one it updated to", function* () {
    is(thisServer(yield* configOf(["serve"], { bundledServer: "/opt/huntaway/huntaway" }), "/data/app/0.2.0/huntaway", 7878).exe, "/opt/huntaway/huntaway")
  })
  live("systemd_reads_the_unit_without_complaint", function* () {
    const [fs, dir] = [yield* FileSystem.FileSystem, yield* tempDir]
    const [cwd, file] = [`${dir}/100% a b`, `${dir}/huntaway-7999.service`]
    yield* fs.makeDirectory(cwd)
    const unit = text(
      spec({ exe: "/bin/true", shell: "/bin/sh", cwd, port: 7999, env: [["HUNTAWAY_X", 'a"b%c$d\\e']], args: ["serve", "--name", "it's 100%"] }),
    )
    yield* fs.writeFileString(file, unit)
    const r = spawnSync("systemd-analyze", ["verify", file], { encoding: "utf8" })
    if (r.error !== undefined) return
    eq(
      `${r.stdout}${r.stderr}`.split("\n").filter((l) => l.includes(file) || l.includes("huntaway-7999.service")),
      [],
    )
  })
})
