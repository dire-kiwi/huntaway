import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Option, Stream } from "effect"
import type { Scope } from "effect"
import { AgentConfigId, LinkId, ProfileId, Timestamp } from "@huntaway/contracts"
import type { ProfilePatch, Reviewer } from "@huntaway/contracts"
import { TestBoard } from "@huntaway/testing"
import { DataDir } from "../platform/DataDir.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { AgentConfigRepo } from "./AgentConfigRepo.ts"
import { AgentConfigs } from "./AgentConfigs.ts"
import { checkAgentAccess, defaultCloneDir, parseGithubAccount } from "./checks.ts"
import { ProfileRepo } from "./ProfileRepo.ts"
import { Profiles } from "./Profiles.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)
const tag = <A, E extends { readonly _tag: string }>(eff: Effect.Effect<A, E>) => Effect.map(Effect.flip(eff), (e) => e._tag)
const rev = (fields: Partial<Reviewer> = {}): Reviewer => Object.assign({ claude_config_id: null, model: null, effort: null }, fields)
const insertProfile = (id: string, name: string) =>
  Effect.flatMap(ProfileRepo, (repo) => repo.insert(ProfileId.make(id), Timestamp.make("2026-01-01T00:00:00.000Z"), { name }))
const insertProject = (profileId: ProfileId, scratch: string, worktrees: string) =>
  Effect.flatMap(
    Db,
    ({ sql }) =>
      sql`INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at) VALUES ('pr', ${profileId}, 'x', 'X', '/x', ${scratch}, ${worktrees}, '')`,
  ).pipe(Effect.orDie)
type Env = Profiles | ProfileRepo | AgentConfigs | AgentConfigRepo | Db | Events | DataDir | FileSystem.FileSystem | Scope.Scope
type ProfilesSvc = Effect.Success<typeof Profiles>
const boardTest = <A>(
  name: string,
  f: (profiles: ProfilesSvc) => Generator<Effect.Effect<unknown, object | string | void, Env>, A, never>,
  opts?: Parameters<typeof TestBoard>[0],
) => it.effect(name, () => Effect.flatMap(Profiles, (p) => Effect.gen(() => f(p))).pipe(Effect.scoped, Effect.provide(TestBoard(opts))))

describe("Profiles", () => {
  boardTest("ensure makes a profile only if none has its name", function* (profiles) {
    const p = Option.getOrThrow(yield* profiles.ensure("personal", "/claude/personal"))
    const configs = yield* (yield* AgentConfigRepo).list
    is(p.name, "personal")
    eq(
      configs.map((c) => `${c.name}:${c.config_dir}`),
      ["personal:/claude/personal"],
    )
    eq(
      p.claude_config_ids,
      configs.map((c) => c.id),
    )
    eq(
      [
        Option.isNone(yield* profiles.ensure("personal", "/claude/personal")),
        Option.isNone(yield* profiles.ensure("Personal", "/elsewhere")),
        (yield* profiles.list).length,
      ],
      [true, true, 1],
    )
    const work = Option.getOrThrow(yield* profiles.ensure("work", "/claude/personal"))
    eq(work.claude_config_ids, p.claude_config_ids)
    eq(
      [(yield* (yield* AgentConfigRepo).list).length, yield* (yield* FileSystem.FileSystem).exists(`${(yield* DataDir).profileDir(work.id)}/scratch`)],
      [1, true],
    )
  })
  boardTest(
    "the --profile flags make their profiles when the server starts",
    function* (profiles) {
      eq(
        (yield* profiles.list).map((p) => p.name),
        ["work"],
      )
    },
    { profiles: [{ name: "work", dir: "/claude/work" }] },
  )
  it("profiles clone into a folder named after them by default", () => {
    eq(["personal", " a/b ", "", " ", ".", ".."].map(defaultCloneDir), ["~/personal", "~/a-b", "~", "~", "~", "~"])
  })
  it("checks GitHub accounts and tidies agent access", () => {
    eq([" octocat ", "ghe.example.com/me", "--user=x"].map(parseGithubAccount), ["octocat", "ghe.example.com/me", null])
    eq(checkAgentAccess("work", [" personal ", "work", "", "lab", "personal"]), ["lab", "personal"])
    eq(checkAgentAccess("work", ["lab", "*"]), ["*"])
  })
  boardTest("keeps their GitHub account", function* (profiles) {
    const p = yield* profiles.create({ name: "work", github_account: " work-me " })
    const upd = (patch: ProfilePatch) => profiles.update(p.id, patch)
    eq(
      [
        p.github_account,
        (yield* profiles.create({ name: "personal" })).github_account,
        yield* tag(profiles.create({ name: "bad", github_account: "--user=x" })),
      ],
      ["work-me", null, "Invalid"],
    )
    eq(
      [(yield* upd({ github_account: "ghe.example.com/me" })).github_account, (yield* upd({ github_account: "" })).github_account],
      ["ghe.example.com/me", null],
    )
  })
  boardTest("choose reviewers and summarizers, tidied and checked", function* (profiles) {
    const codex = yield* (yield* AgentConfigs).create({ name: "Codex", agent: "codex" })
    const p = yield* profiles.create({ name: "work", reviewers: [rev({ claude_config_id: codex.id, model: " " })], summarizers: [rev({ model: "haiku" })] })
    const upd = (patch: ProfilePatch) => profiles.update(p.id, patch)
    eq(p.reviewers, [{ claude_config_id: codex.id, model: null, effort: null }])
    eq(p.summarizers, [{ claude_config_id: null, model: "haiku", effort: null }])
    eq((yield* profiles.create({ name: "home" })).reviewers, [])
    is(yield* tag(profiles.create({ name: "bad", reviewers: [rev({ claude_config_id: AgentConfigId.make("nope") })] })), "Invalid")
    const p2 = yield* upd({ reviewers: [rev({ model: "" })], summarizers: [rev()] })
    eq([...p2.reviewers, ...p2.summarizers, ...(yield* upd({ summarizers: [rev({ effort: "low" })] })).reviewers], [])
    is(yield* tag(upd({ reviewers: Array.from({ length: 7 }, () => rev()) })), "Invalid")
  })
  boardTest("can have several summarizers with skills and a prompt; reviewers lose the name", function* (profiles) {
    const p = yield* profiles.create({
      name: "work",
      summarizers: [
        rev({ name: " Baseline ", model: "haiku" }),
        rev({ name: "Skilled", skills: [" /tldr ", "changelog", "tldr", ""], prompt: "  Be brief.  " }),
      ],
    })
    eq(p.summarizers, [
      { claude_config_id: null, model: "haiku", effort: null, name: "Baseline" },
      { claude_config_id: null, model: null, effort: null, name: "Skilled", skills: ["tldr", "changelog"], prompt: "Be brief." },
    ])
    const p2 = yield* profiles.update(p.id, { reviewers: [rev({ name: "x", skills: [" /audit ", "audit", "b", ""], prompt: "  Only security.\n" })] })
    eq(p2.reviewers, [rev({ skills: ["audit", "b"], prompt: "Only security." })])
    for (const bad of [rev({ skills: ["two words"] }), rev({ prompt: "x".repeat(20_001) }), rev({ skills: Array.from({ length: 21 }, (_, i) => `s${i}`) })]) {
      is(yield* tag(profiles.update(p.id, { reviewers: [bad] })), "Invalid")
    }
    eq((yield* profiles.update(p.id, { summarizers: null })).summarizers, [])
  })
  boardTest("a deleted reviewer config doesn't stop saving other settings", function* (profiles) {
    const configs = yield* AgentConfigs
    const gone = yield* configs.create({ name: "Gone" })
    const spec: Reviewer = { claude_config_id: gone.id, model: "haiku", effort: null }
    const p = yield* profiles.create({ name: "work", reviewers: [spec], summarizers: [spec] })
    yield* configs.delete(gone.id)
    const p2 = yield* profiles.update(p.id, { name: "job", reviewers: [spec], summarizers: [spec] })
    const unk = rev({ claude_config_id: AgentConfigId.make("nope") })
    is(p2.name, "job")
    eq(p2.reviewers, [spec])
    eq(p2.summarizers, [spec])
    eq([yield* tag(profiles.update(p.id, { summarizers: [unk] })), yield* tag(profiles.update(p.id, { reviewers: [unk] }))], ["Invalid", "Invalid"])
  })
  boardTest("keep their clone folder, and Asana is on by default", function* (profiles) {
    const p = yield* profiles.create({ name: "personal" })
    const upd = (patch: ProfilePatch) => profiles.update(p.id, patch)
    eq([(yield* profiles.create({ name: "work", clone_dir: " ~/src/work " })).clone_dir, p.clone_dir, p.asana_enabled], ["~/src/work", null, true])
    is((yield* profiles.create({ name: "home", asana_enabled: false })).asana_enabled, false)
    for (const bad of ["src", "~work"]) is(yield* tag(profiles.create({ name: "bad", clone_dir: bad })), "Invalid", bad)
    eq([(yield* upd({ clone_dir: "/srv/repos" })).clone_dir, yield* tag(upd({ clone_dir: "repos" }))], ["/srv/repos", "Invalid"])
    eq([(yield* upd({ name: "job" })).clone_dir, (yield* upd({ clone_dir: " " })).clone_dir], ["/srv/repos", null])
  })
  boardTest("keep their tint", function* (profiles) {
    const p = yield* profiles.create({ name: "work", tint: " #22C55E " })
    const upd = (patch: ProfilePatch) => profiles.update(p.id, patch)
    eq([p.tint, (yield* profiles.create({ name: "personal" })).tint], ["#22c55e", null])
    for (const tint of ["red", "#fff"]) is(yield* tag(profiles.create({ name: "bad", tint })), "Invalid", tint)
    eq([(yield* upd({ tint: "#0ea5e9" })).tint, (yield* upd({ name: "work" })).tint, (yield* upd({ tint: null })).tint], ["#0ea5e9", "#0ea5e9", null])
    yield* upd({ tint: "#0ea5e9" })
    is((yield* upd({ tint: "" })).tint, null)
  })
  boardTest("names are required and unique whatever their case", function* (profiles) {
    const [personal, work] = [yield* profiles.create({ name: " personal " }), yield* profiles.create({ name: "work" })]
    eq([personal.name, yield* tag(profiles.create({ name: "Personal" })), yield* tag(profiles.create({ name: " " }))], ["personal", "Conflict", "Invalid"])
    for (const [bad, want] of Object.entries({ "": "Invalid", " ": "Invalid", " PERSONAL": "Conflict" }))
      is(yield* tag(profiles.update(work.id, { name: bad })), want, bad)
    eq(
      [
        (yield* profiles.get(work.id)).name,
        (yield* profiles.update(personal.id, { name: "Personal" })).name,
        (yield* profiles.update(work.id, { name: " office " })).name,
      ],
      ["work", "Personal", "office"],
    )
  })
  boardTest("profiles sharing a name in another case can still be saved", function* (profiles) {
    yield* insertProfile("upper", "Work")
    yield* insertProfile("lower", "work")
    for (const [id, name] of Object.entries({ upper: "Work", lower: "work" })) {
      const saved = yield* profiles.update(ProfileId.make(id), { name: ` ${name} `, default_model: " haiku ", default_output_style: " Concise " })
      eq([saved.name, saved.default_model, saved.default_output_style], [name, "haiku", "Concise"])
    }
    const lower = ProfileId.make("lower")
    eq([yield* tag(profiles.update(lower, { name: "WORK" })), (yield* profiles.update(lower, { name: "office" })).name], ["Conflict", "office"])
  })
  boardTest("its assistant's and threads' configs are among its own, and go back to the default when it drops them", function* (profiles) {
    const configs = yield* AgentConfigs
    const [a, b] = [yield* configs.create({ name: "a" }), yield* configs.create({ name: "b" })]
    eq(
      [
        yield* tag(profiles.create({ name: "x", claude_config_ids: [a.id], assistant_config_id: b.id })),
        yield* tag(profiles.create({ name: "x", claude_config_ids: [AgentConfigId.make("nope")] })),
      ],
      ["Invalid", "Invalid"],
    )
    const p = yield* profiles.create({ name: "work", claude_config_ids: [a.id, b.id, a.id], assistant_config_id: b.id, threads_config_id: null })
    const p2 = yield* profiles.update(p.id, { claude_config_ids: [a.id] })
    eq(p.claude_config_ids, [a.id, b.id])
    eq(p2.claude_config_ids, [a.id])
    eq(
      [
        p.assistant_config_id,
        p2.assistant_config_id,
        yield* tag(profiles.update(p.id, { threads_config_id: b.id })),
        (yield* profiles.update(p.id, { threads_config_id: a.id })).threads_config_id,
      ],
      [b.id, null, "Invalid", a.id],
    )
  })
  boardTest("HE-162: its assistant's model and effort are for its assistant config's agent, and go when that changes", function* (profiles) {
    const configs = yield* AgentConfigs
    const [claude, claude2, codex] = [
      yield* configs.create({ name: "claude" }),
      yield* configs.create({ name: "claude2" }),
      yield* configs.create({ name: "codex", agent: "codex" }),
    ]
    const p = yield* profiles.create({ name: "work", claude_config_ids: [claude.id, claude2.id, codex.id] })
    const upd = (patch: ProfilePatch) => profiles.update(p.id, patch)
    eq([p.assistant_model, p.assistant_effort], [null, null])
    const onCodex = yield* upd({ assistant_config_id: codex.id, assistant_model: " gpt-6.1-sol ", assistant_effort: "xhigh" })
    eq([onCodex.assistant_config_id, onCodex.assistant_model, onCodex.assistant_effort], [codex.id, "gpt-6.1-sol", "xhigh"])
    is((yield* upd({ assistant_model: "  " })).assistant_model, null)
    yield* upd({ assistant_model: "gpt-6.1-sol" })
    is((yield* upd({ default_model: "opus", claude_config_ids: [codex.id, claude.id] })).assistant_model, "gpt-6.1-sol")
    const back = yield* upd({ claude_config_ids: [claude.id, claude2.id, codex.id], assistant_config_id: claude.id })
    eq([back.assistant_model, back.assistant_effort], [null, null])
    yield* upd({ assistant_model: "opus", assistant_effort: "high" })
    const same = yield* upd({ assistant_config_id: claude2.id })
    const given = yield* upd({ assistant_config_id: codex.id, assistant_model: "o5", assistant_effort: null })
    const dropped = yield* upd({ claude_config_ids: [claude.id] })
    eq(
      [same.assistant_model, same.assistant_effort, given.assistant_model, given.assistant_effort, dropped.assistant_config_id, dropped.assistant_model],
      ["opus", "high", "o5", null, null, null],
    )
    const first = yield* profiles.create({ name: "codexfirst", claude_config_ids: [codex.id, claude.id], assistant_model: "o5" })
    eq(
      [
        (yield* profiles.update(first.id, { assistant_config_id: codex.id })).assistant_model,
        yield* tag(profiles.update(first.id, { assistant_config_id: claude2.id })),
      ],
      ["o5", "Invalid"],
    )
  })
  boardTest("takes no assistant host but this one, as no host is linked yet", function* (profiles) {
    const p = yield* profiles.create({ name: "work" })
    eq(
      [
        yield* tag(profiles.update(p.id, { assistant_host: LinkId.make("elsewhere") })),
        (yield* profiles.update(p.id, { assistant_host: null })).assistant_host,
      ],
      ["Invalid", null],
    )
  })
  boardTest("deleting a profile deletes its projects, its tasks and its folders", function* (profiles) {
    const [fs, dataDir, { sql }] = [yield* FileSystem.FileSystem, yield* DataDir, yield* Db]
    const [p, other] = [yield* profiles.create({ name: "work" }), yield* profiles.create({ name: "other" })]
    yield* insertProject(p.id, `${dataDir.projectDir("pr")}/scratch`, `${dataDir.projectDir("pr")}/worktrees`)
    yield* fs.makeDirectory(`${dataDir.projectDir("pr")}/scratch`, { recursive: true }).pipe(Effect.orDie)
    const task = (id: string, profileId: string, projectId: string | null, kind = "task") =>
      sql`INSERT INTO tasks ${sql.insert({ id, profile_id: profileId, project_id: projectId, kind, title: id, last_activity_at: "", created_at: "", updated_at: "" })}`.pipe(
        Effect.orDie,
      )
    for (const t of [task("in-project", p.id, "pr"), task("scratch", p.id, null), task("review", p.id, null, "review"), task("others", other.id, null)])
      yield* t
    yield* sql`UPDATE tasks SET running = 1 WHERE id = 'scratch'`.pipe(Effect.orDie)
    is(yield* tag(profiles.delete(p.id)), "Conflict")
    yield* sql`UPDATE tasks SET running = 0`.pipe(Effect.orDie)
    const watch = yield* (yield* Events).watch(undefined)
    yield* profiles.delete(p.id)
    const events = yield* watch.live.pipe(Stream.take(3), Stream.runCollect)
    const left = yield* sql<{ readonly id: string }>`SELECT id FROM tasks`.pipe(Effect.orDie)
    eq(
      events.map((e) => e.type),
      ["project_deleted", "task_deleted", "profiles_changed"],
    )
    eq(
      left.map((r) => r.id),
      ["others"],
    )
    eq(
      [
        yield* fs.exists(dataDir.projectDir("pr")),
        yield* fs.exists(dataDir.profileDir(p.id)),
        yield* fs.exists(dataDir.profileDir(other.id)),
        yield* tag(profiles.delete(p.id)),
      ],
      [false, false, true, "ProfileNotFound"],
    )
  })
  boardTest("deleting a profile keeps its folder if another profile's project uses it", function* (profiles) {
    const [fs, dataDir] = [yield* FileSystem.FileSystem, yield* DataDir]
    const [gone, kept] = [yield* profiles.create({ name: "gone" }), yield* profiles.create({ name: "kept" })]
    const folder = dataDir.profileDir(gone.id)
    yield* insertProject(kept.id, "/s", `${folder}/worktrees`)
    yield* profiles.delete(gone.id)
    assert.isTrue(yield* fs.exists(`${folder}/scratch`))
  })
})
