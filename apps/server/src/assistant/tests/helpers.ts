import { assert } from "@effect/vitest"
import { Effect, FileSystem, Result, Schema } from "effect"
import { SqlClient } from "effect/sql"
import { TaskId, Timestamp } from "@huntaway/contracts"
import type { Profile, Task } from "@huntaway/contracts"
import { AgentTools } from "../../agents/AgentTools.ts"
import { Profiles } from "../../profiles/Profiles.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { Assistant } from "../Assistant.ts"
import { CLIENT_SECRET_ENV, CREDENTIALS_ENV, SERVER, serverConfig } from "../googleText.ts"

export const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
export const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)
export const inc = (s: string, ...parts: ReadonlyArray<string>) => parts.forEach((p) => assert.include(s, p))
export const noInc = (s: string, ...parts: ReadonlyArray<string>) => parts.forEach((p) => assert.notInclude(s, p))
export const die = <A, E, R>(fx: Effect.Effect<A, E, R>) => fx.pipe(Effect.orDie)
export const tag = <A, E extends { readonly _tag: string }, R>(fx: Effect.Effect<A, E, R>) => die(Effect.map(Effect.flip(fx), (e) => e._tag))
export const json = (v: unknown): string => Result.getOrElse(Schema.encodeResult(Schema.fromJsonString(Schema.Unknown))(v), () => "")
export const profile = (name: string) => die(Effect.flatMap(Profiles, (p) => p.create({ name })))
export const opened = (p: Profile) => die(Effect.flatMap(Assistant, (a) => a.open(p.id)))

export const writeMode = (file: string, content: string, mode = 0o600) =>
  die(
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      yield* fs.makeDirectory(file.slice(0, file.lastIndexOf("/")), { recursive: true })
      yield* fs.writeFileString(file, content)
      yield* fs.chmod(file, mode)
    }),
  )

export const threadUnder = (assistant: Task, title = "A routine", workDir = assistant.work_dir) =>
  Effect.gen(function* () {
    const id = TaskId.make(`${title.toLowerCase().replaceAll(/\W+/g, "-")}-${assistant.id.slice(0, 8)}-${workDir === assistant.work_dir ? "own" : "other"}`)
    const repo = yield* TaskRepo
    const columns = { title, status: "in_progress" as const, task_type: "routine" as const, parent_id: assistant.id, work_dir: workDir }
    yield* repo.insert(id, { family: "assistant", profile_id: assistant.profile_id, project_id: null, generateTitle: false, columns }, assistant.created_at)
    return (yield* repo.get(id)) ?? assert.fail("no thread")
  })

export const insertRoutine = (profileId: Profile["id"], parentId: TaskId, title: string) =>
  Effect.gen(function* () {
    const AT = Timestamp.make("2026-11-12T00:00:00.000Z")
    const id = TaskId.make("routine-1")
    yield* die(
      (yield* SqlClient.SqlClient)`INSERT INTO tasks (id, profile_id, parent_id, title, status, task_type, kind, number, last_activity_at, created_at, updated_at)
        VALUES (${id}, ${profileId}, ${parentId}, ${title}, 'todo', 'routine', 'task', 2, ${AT}, ${AT}, ${AT})`,
    )
    return id
  })

export const CLIENT = '{"installed": {"client_id": "id.apps.googleusercontent.com", "client_secret": "shh", "redirect_uris": ["http://localhost"]}}'
export const creds = (refresh: string | null, scopes: ReadonlyArray<string>, tokenUri = "https://oauth2.googleapis.com/token") =>
  json({ token: "at", refresh_token: refresh, token_uri: tokenUri, client_id: "id", client_secret: "shh", scopes, expiry: null })

export const googleConfig = (dir: string, email: string | null = null) =>
  Effect.gen(function* () {
    const bin = `${dir}/uvx`
    yield* writeMode(bin, "#!/bin/sh\n", 0o755)
    const c = serverConfig("/home/nobody", email)
    return { ...c, command: bin, env: { ...c.env, [CLIENT_SECRET_ENV]: `${dir}/client_secret.json`, [CREDENTIALS_ENV]: `${dir}/credentials` } }
  })

export const googleServerId = Effect.flatMap(AgentTools, (t) =>
  Effect.map(t.global, (all) => all.mcp_servers.find((s) => s.name === SERVER)?.id ?? assert.fail("no google server")),
)
export const setGoogleConfig = (config: unknown) =>
  die(Effect.flatMap(googleServerId, (id) => Effect.flatMap(AgentTools, (t) => t.updateServer(null, id, { config }))))
