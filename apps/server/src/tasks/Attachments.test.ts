import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Layer, Queue, Result } from "effect"
import type { Scope } from "effect"
import { Base64 } from "effect/encoding"
import { SqlClient } from "effect/sql"
import { TestClock } from "effect/testing"
import { TaskId } from "@huntaway/contracts"
import { TestPlatform } from "@huntaway/testing"
import { DataDir } from "../platform/DataDir.ts"
import { Attachments, cleanName, decodeStrictBase64, idsIn, MAX_BYTES, mime, UNUSED_FOR_MILLIS } from "./Attachments.ts"
import { deq, eq, isFalse, isTrue, tag } from "./tests/helpers.ts"

const A = "0123456789abcdef0123456789abcdef"
const B = "fedcba9876543210fedcba9876543210"
const NOW = 1_794_441_600_000
const HOUR = 60 * 60 * 1000

type Env = Attachments | DataDir | FileSystem.FileSystem | SqlClient.SqlClient | Scope.Scope
const test =
  (name: string) =>
  <E>(body: Effect.Effect<void, E, Env>) =>
    it.effect(name, () => body.pipe(Effect.scoped, Effect.provide(Attachments.layer.pipe(Layer.provideMerge(TestPlatform())))))

const insertTask = (id: string, description: string) =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    yield* sql`INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('me', 'me', '')`
    yield* sql`INSERT INTO tasks ${sql.insert({ id, profile_id: "me", title: id, description, last_activity_at: "", created_at: "", updated_at: "" })}`
    return TaskId.make(id)
  }).pipe(Effect.orDie)

const folder = (id: string, ageMillis: number) =>
  Effect.gen(function* () {
    const [fs, path] = [yield* FileSystem.FileSystem, (yield* DataDir).attachment(id)]
    yield* fs.makeDirectory(path, { recursive: true })
    yield* fs.writeFileString(`${path}/x.png`, "x")
    const seconds = (NOW - ageMillis) / 1000
    yield* fs.utimes(path, seconds, seconds)
    return path
  }).pipe(Effect.orDie)

const listed = (id: string) => `Attached files:\n- /data/attachments/${id}/x.png`
const inJson = (id: string) => `{"text":"Attached files:\\n- /data/attachments/${id}/x.png"}`
const exists = (path: string) => Effect.flatMap(FileSystem.FileSystem, (fs) => fs.exists(path)).pipe(Effect.orDie)

describe("attachments, pure", () => {
  it("parses attachment ids, cleans names, detects mime types and validates strict base64", () => {
    deq(idsIn(`Attached files:\n- /home/me/.local/share/huntaway/attachments/${A}/x.png\n{"text":"C:\\\\data\\\\attachments\\\\${B}\\\\y.txt"}`), [A, B])
    eq(idsIn("attachments/0123/x attachments attachments/").length, 0)
    for (const [given, want] of [
      ["Screenshot 2026-10-24 at 10.00.png", "Screenshot_2026-10-24_at_10.00.png"],
      ["../../etc/passwd", "passwd"],
      ["..\\x.txt", "x.txt"],
      ["..", "file"],
      [".env", "env"],
      ["ü.png", "_.png"],
    ] as const)
      eq(cleanName(given), want)
    const long = cleanName(`${"a".repeat(200)}.png`)
    isTrue(long.length === 100 && long.endsWith(".png"))
    for (const [name, want] of [
      ["voice-note-1.wav", "audio/wav"],
      ["memo.M4A", "audio/mp4"],
      ["x.caf", "audio/x-caf"],
      ["x.png", "image/png"],
      ["Makefile", "application/octet-stream"],
    ] as const)
      eq(mime(name), want)
    deq(
      Result.map(decodeStrictBase64("aGk="), (b) => [...b]),
      Result.succeed([104, 105]),
    )
    for (const bad of ["aGk", "aG-_", "aGk=\n", "a=Gk", "aGk==="]) isTrue(Result.isFailure(decodeStrictBase64(bad)), bad)
  })
})

describe("Attachments", () => {
  test("saves an upload under a clean name, enforces size/base64, and validates download paths")(
    Effect.gen(function* () {
      const [attachments, dataDir] = [yield* Attachments, yield* DataDir]
      const saved = yield* attachments.upload("../My notes.txt", ` ${Base64.encode("hello")}\n`)
      assert.match(saved.id, /^[0-9a-f]{32}$/)
      deq([saved.name, saved.size, saved.mime, saved.path], ["My_notes.txt", 5, "text/plain", `${dataDir.attachment(saved.id)}/My_notes.txt`])
      deq(yield* attachments.get(saved.id, saved.name), { name: "My_notes.txt", size: 5, mime: "text/plain", data: Base64.encode("hello") })
      for (const [id, name] of [
        [saved.id, "../My_notes.txt"],
        [saved.id, "My notes.txt"],
        ["../x", saved.name],
        [saved.id.slice(1), saved.name],
        [A, saved.name],
      ] as const)
        eq(yield* tag(attachments.get(id, name)), "AttachmentNotFound", `${id}/${name}`)
      const refused = yield* Effect.flip(attachments.upload("x.txt", "aGk"))
      deq([refused.field, refused.reason], ["data", "data must be base64"])
      eq((yield* attachments.upload("ok.bin", Base64.encode(new Uint8Array(MAX_BYTES)))).size, MAX_BYTES)
      assert.match((yield* Effect.flip(attachments.upload("big.bin", Base64.encode(new Uint8Array(MAX_BYTES + 1))))).reason, /big\.bin is larger than 10 MB/)
    }),
  )

  test("finds a task's references and gives an agent only its own and prompt's attachment dirs")(
    Effect.gen(function* () {
      const [attachments, dataDir, sql] = [yield* Attachments, yield* DataDir, yield* SqlClient.SqlClient]
      const ids = ["a", "b", "c", "d", "e"].map((c) => c.repeat(32))
      const task = yield* insertTask("t", listed(ids[0] ?? ""))
      yield* sql`INSERT INTO task_queue (task_id, text, source, created_at) VALUES (${task}, ${listed(ids[1] ?? "")}, 'user', '')`
      yield* sql`INSERT INTO task_steers (id, seq, task_id, run_id, text, source, created_at) VALUES ('s', 1, ${task}, 'r', ${listed(ids[2] ?? "")}, 'user', '')`
      yield* sql`INSERT INTO thread_items (task_id, id, pos, type, data, created_at, updated_at) VALUES (${task}, 'i', 1, 'user', ${inJson(ids[3] ?? "")}, '', '')`
      yield* sql`INSERT INTO thread_requests (task_id, id, pos, type, open, data, created_at, updated_at) VALUES (${task}, 'q', 1, 'question', 1, ${inJson(ids[4] ?? "")}, '', '')`
      yield* insertTask("other", "nothing attached")
      deq([...(yield* attachments.ofTask(task))].toSorted(), ids)
      deq([...(yield* attachments.referenced)].toSorted(), ids)
      deq([...(yield* attachments.ofTask(TaskId.make("other")))], [])
      const [mine, theirs, sent, gone] = ["1", "2", "3", "4"].map((x) => x.repeat(32))
      for (const id of [mine, theirs, sent]) yield* folder(id ?? "", 0)
      const at = (id: string | undefined) => `Attached files:\n- ${dataDir.attachment(id ?? "")}/x.png`
      const mineTask = yield* insertTask("mine", `${at(mine)}\n${at(gone)}`)
      yield* insertTask("theirs", at(theirs))
      deq((yield* attachments.dirsFor(mineTask, `Look\n\n${at(sent)}`)).toSorted(), [dataDir.attachment(mine ?? ""), dataDir.attachment(sent ?? "")])
    }),
  )

  test("removes unreferenced folders on delete/prune, and runs pruner on start and every 6 hours")(
    Effect.gen(function* () {
      const attachments = yield* Attachments
      yield* TestClock.setTime(NOW)
      const [old, kept, fresh] = [
        yield* folder(A, UNUSED_FOR_MILLIS + HOUR),
        yield* folder(B, UNUSED_FOR_MILLIS + HOUR),
        yield* folder("c".repeat(32), UNUSED_FOR_MILLIS - HOUR),
      ]
      yield* insertTask("t", `see attachments/${B}/x.png`)
      eq(yield* attachments.prune, 1)
      deq([yield* exists(old), yield* exists(kept), yield* exists(fresh)], [false, true, true])
      yield* attachments.removeUnreferenced(new Set([B, "c".repeat(32)]))
      deq([yield* exists(kept), yield* exists(fresh)], [true, false])
      const draft = yield* folder(A, UNUSED_FOR_MILLIS - HOUR)
      const runs = yield* Queue.unbounded<number>()
      const counted = Layer.succeed(Attachments, Attachments.of({ ...attachments, prune: Effect.tap(attachments.prune, (n) => Queue.offer(runs, n)) }))
      yield* Layer.build(Attachments.pruner.pipe(Layer.provide(counted)))
      eq(yield* Queue.take(runs), 0)
      isTrue(yield* exists(draft))
      yield* TestClock.adjust("6 hours")
      eq(yield* Queue.take(runs), 1)
      isFalse(yield* exists(draft))
    }),
  )
})
