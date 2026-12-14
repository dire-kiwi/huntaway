import { Clock, Context, Effect, FileSystem, Layer, Option, Result, Schedule, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { Base64 } from "effect/encoding"
import { AttachmentId, Invalid } from "@huntaway/contracts"
import type { Attachment, AttachmentData, TaskId } from "@huntaway/contracts"
import { NullableText, rowsOf } from "../platform/columns.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Db } from "../platform/Db.ts"

export class AttachmentNotFound extends Schema.TaggedError<AttachmentNotFound, { readonly brand: unique symbol }>()("AttachmentNotFound", {
  id: Schema.String,
  file: Schema.String,
}) {}

export const MAX_BYTES = 10 * 1024 * 1024
export const UNUSED_FOR_MILLIS = 7 * 24 * 60 * 60 * 1000

export const cleanName = (name: string): string => {
  const base = name.split(/[/\\]/).at(-1) ?? ""
  let out = Array.from(base)
    .map((c) => (/^[A-Za-z0-9._-]$/.test(c) ? c : "_"))
    .join("")
    .replace(/^\.+/, "")
  if (out.length > 100) {
    const i = out.lastIndexOf(".")
    const ext = i >= 0 && out.length - i <= 10 ? out.slice(i) : ""
    out = `${out.slice(0, 100 - ext.length)}${ext}`
  }
  return out === "" ? "file" : out
}

const MIME: Readonly<Record<string, string>> = {
  png: "image/png",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  gif: "image/gif",
  webp: "image/webp",
  svg: "image/svg+xml",
  bmp: "image/bmp",
  pdf: "application/pdf",
  json: "application/json",
  txt: "text/plain",
  md: "text/plain",
  log: "text/plain",
  csv: "text/plain",
  diff: "text/plain",
  patch: "text/plain",
  wav: "audio/wav",
  m4a: "audio/mp4",
  mp4a: "audio/mp4",
  aac: "audio/aac",
  mp3: "audio/mpeg",
  ogg: "audio/ogg",
  oga: "audio/ogg",
  opus: "audio/ogg",
  caf: "audio/x-caf",
}

export const mime = (name: string): string => MIME[(name.split(".").at(-1) ?? "").toLowerCase()] ?? "application/octet-stream"

export const idsIn = (text: string): ReadonlyArray<string> => {
  const out: Array<string> = []
  const word = "attachments"
  for (let i = text.indexOf(word); i >= 0; i = text.indexOf(word, i + word.length)) {
    const rest = text.slice(i + word.length).replace(/^[/\\]+/, "")
    const id = rest.slice(0, 32)
    if (/^[0-9A-Fa-f]{32}$/.test(id) && /^[/\\]/.test(rest.slice(32))) out.push(id)
  }
  return out
}

export const decodeStrictBase64 = (data: string): Result.Result<Uint8Array, Invalid> => {
  const bad = Result.fail(new Invalid({ field: "data", reason: "data must be base64" }))
  if (data.length % 4 !== 0 || !/^[A-Za-z0-9+/]*={0,2}$/.test(data)) return bad
  return Result.match(Base64.decode(data), { onFailure: () => bad, onSuccess: (bytes) => Result.succeed(bytes) })
}

const decodedSize = (data: string): number => (data.length / 4) * 3 - (data.endsWith("==") ? 2 : data.endsWith("=") ? 1 : 0)
const texts = rowsOf(Schema.Struct({ text: NullableText }))
const collect = (rows: ReadonlyArray<ReadonlyArray<{ readonly text: string | null }>>): ReadonlySet<string> =>
  new Set(rows.flatMap((list) => list.flatMap((r) => (r.text === null ? [] : idsIn(r.text)))))

export class Attachments extends Context.Service<Attachments>()("huntaway-server/tasks/Attachments", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    const dataDir = yield* DataDir
    const fs = yield* FileSystem.FileSystem
    const random = yield* SecureRandom.SecureRandom

    const ofTask = Effect.fn("Attachments.ofTask")(function* (task: TaskId) {
      return collect(
        yield* Effect.all(
          [
            texts(sql`SELECT description AS text FROM tasks WHERE id = ${task}`),
            texts(sql`SELECT text FROM task_queue WHERE task_id = ${task} AND instr(text, 'attachments') > 0`),
            texts(sql`SELECT text FROM task_steers WHERE task_id = ${task} AND instr(text, 'attachments') > 0`),
            texts(sql`SELECT data AS text FROM thread_items WHERE task_id = ${task} AND instr(data, 'attachments') > 0`),
            texts(sql`SELECT data AS text FROM thread_requests WHERE task_id = ${task} AND instr(data, 'attachments') > 0`),
          ],
          { concurrency: 1 },
        ),
      )
    })

    const referenced = Effect.map(
      Effect.all(
        [
          texts(sql`SELECT description AS text FROM tasks WHERE instr(description, 'attachments') > 0`),
          texts(sql`SELECT text FROM task_queue WHERE instr(text, 'attachments') > 0`),
          texts(sql`SELECT text FROM task_steers WHERE instr(text, 'attachments') > 0`),
          texts(sql`SELECT data AS text FROM thread_items WHERE instr(data, 'attachments') > 0`),
          texts(sql`SELECT data AS text FROM thread_requests WHERE instr(data, 'attachments') > 0`),
          texts(sql`SELECT 'attachments/' || id || '/' || name AS text FROM project_images`),
        ],
        { concurrency: 1 },
      ),
      collect,
    ).pipe(Effect.withSpan("Attachments.referenced"))

    const isDir = (path: string) =>
      fs.stat(path).pipe(
        Effect.map((i) => i.type === "Directory"),
        Effect.orElseSucceed(() => false),
      )
    const removeFolder = (id: string) =>
      fs.remove(dataDir.attachment(id), { recursive: true }).pipe(
        Effect.as(true),
        Effect.catch((e) => Effect.as(Effect.logWarning(`attachments: removing ${id}: ${e.message}`), false)),
      )

    const save = Effect.fn("Attachments.save")(function* (given: string, bytes: Uint8Array): Effect.fn.Return<Attachment, Invalid> {
      if (bytes.length > MAX_BYTES) return yield* new Invalid({ field: "data", reason: `${given} is larger than ${MAX_BYTES / 1024 / 1024} MB` })
      const id = AttachmentId.make((yield* random.uuidV4()).replaceAll("-", ""))
      const name = cleanName(given)
      const folder = dataDir.attachment(id)
      const path = `${folder}/${name}`
      yield* fs.makeDirectory(folder, { recursive: true }).pipe(
        Effect.andThen(fs.writeFile(path, bytes)),
        Effect.mapError((e) => new Invalid({ field: "data", reason: `saving ${name}: ${e.message}` })),
      )
      return { id, name, path, size: bytes.length, mime: mime(name) }
    })

    const upload = Effect.fn("Attachments.upload")(function* (given: string, data: string): Effect.fn.Return<Attachment, Invalid> {
      const b64 = data.trim()
      if (decodedSize(b64) > MAX_BYTES) return yield* new Invalid({ field: "data", reason: `${given} is larger than ${MAX_BYTES / 1024 / 1024} MB` })
      return yield* save(given, yield* Effect.fromResult(decodeStrictBase64(b64)))
    })

    const get = Effect.fn("Attachments.get")(function* (id: string, name: string): Effect.fn.Return<AttachmentData, AttachmentNotFound> {
      if (!/^[0-9A-Fa-f]{32}$/.test(id) || name !== cleanName(name)) return yield* new AttachmentNotFound({ id, file: name })
      const bytes = yield* fs.readFile(`${dataDir.attachment(id)}/${name}`).pipe(Effect.mapError(() => new AttachmentNotFound({ id, file: name })))
      return { name, size: bytes.length, mime: mime(name), data: Base64.encode(bytes) }
    })

    const dirsFor = Effect.fn("Attachments.dirsFor")(function* (task: TaskId, text: string) {
      const ids = new Set([...(yield* ofTask(task)), ...idsIn(text)])
      return yield* Effect.filter(
        [...ids].map((id) => dataDir.attachment(id)),
        isDir,
        { concurrency: 1 },
      )
    })

    const removeUnreferenced = Effect.fn("Attachments.removeUnreferenced")(function* (ids: ReadonlySet<string>) {
      if (ids.size === 0) return
      const keep = yield* referenced
      for (const id of ids) if (!keep.has(id) && (yield* isDir(dataDir.attachment(id)))) yield* removeFolder(id)
    })

    const prune = Effect.gen(function* () {
      const entries = yield* fs.readDirectory(dataDir.attachments).pipe(Effect.orElseSucceed((): ReadonlyArray<string> => []))
      const cutoff = (yield* Clock.currentTimeMillis) - UNUSED_FOR_MILLIS
      const old = yield* Effect.filter(
        entries,
        (id) =>
          fs.stat(dataDir.attachment(id)).pipe(
            Effect.map((info) => Option.match(info.mtime, { onNone: () => false, onSome: (mtime) => mtime.getTime() < cutoff })),
            Effect.orElseSucceed(() => false),
          ),
        { concurrency: 1 },
      )
      if (old.length === 0) return 0
      const keep = yield* referenced
      let removed = 0
      for (const id of old) if (!keep.has(id) && (yield* removeFolder(id))) removed++
      if (removed > 0) yield* Effect.logInfo(`attachments: removed ${removed} no longer referred to`)
      return removed
    }).pipe(Effect.withSpan("Attachments.prune"))

    return { upload, save, get, ofTask, referenced, dirsFor, removeUnreferenced, prune }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
  static readonly pruner = Layer.effectDiscard(Effect.flatMap(Attachments, (a) => a.prune.pipe(Effect.repeat(Schedule.spaced("6 hours")), Effect.forkScoped)))
}
