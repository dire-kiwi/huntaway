import { callRpc, MAX_ATTACHMENT_BYTES, mutate, type AttachmentRef } from "@huntaway/client"
import { AttachmentId } from "@huntaway/contracts"
import { Effect, Schema } from "effect"
import { Atom, AtomRegistry } from "effect/reactivity"
import { nowMillis } from "../../state/clock"
import { isoOf } from "../ui/dates"

export const isImage = (name: string) => /\.(png|jpe?g|gif|webp|svg|bmp)$/i.test(name)

class NotAttached extends Schema.TaggedError<NotAttached, { readonly brand: unique symbol }>()("NotAttached", { message: Schema.String }) {}

const readBase64 = (file: Blob): Effect.Effect<string, NotAttached> =>
  Effect.callback<string, NotAttached>((resume) => {
    const r = new FileReader()
    r.addEventListener("load", () => {
      const text = typeof r.result === "string" ? r.result : ""
      resume(Effect.succeed(text.slice(text.indexOf(",") + 1)))
    })
    r.addEventListener("error", () => resume(Effect.fail(new NotAttached({ message: r.error?.message ?? "couldn't read the file" }))))
    r.readAsDataURL(file)
    return Effect.sync(() => r.abort())
  })

function fileName(file: File) {
  if (file.name && file.name !== "image.png") return file.name
  const ext = file.type.split("/")[1]?.replace("jpeg", "jpg").replace(/\W.*/, "") || "bin"
  return `pasted-${isoOf(nowMillis()).slice(0, 19).replace(/[-:]/g, "").replace("T", "-")}.${ext}`
}

interface FileKey {
  readonly host: string
  readonly id: string
  readonly name: string
}

const b64Bytes = (data: string) => Uint8Array.from(atob(data), (c) => c.charCodeAt(0))
const uploaded = Atom.family((key: FileKey) => Atom.make<Blob | null>(null).pipe(Atom.withLabel(`uploaded ${key.id}`), Atom.setIdleTTL("1 minute")))

export const uploadAttachment = Effect.fn("uploadAttachment")(function* (hostId: string, file: File) {
  const name = fileName(file)
  if (file.size > MAX_ATTACHMENT_BYTES) return yield* new NotAttached({ message: `${name} is larger than ${MAX_ATTACHMENT_BYTES >> 20} MB` })
  const att = yield* mutate("attachments.upload", hostId, { name, data: yield* readBase64(file) })
  const registry = yield* AtomRegistry.AtomRegistry
  registry.set(uploaded({ host: hostId, id: att.id, name: att.name }), file)
  return att
})

const urlAtom = Atom.family((key: FileKey) =>
  Atom.make(
    Effect.fnUntraced(function* (get) {
      const blob =
        get(uploaded(key)) ??
        (yield* callRpc(key.host, "attachments.get", { id: AttachmentId.make(key.id), name: key.name }).pipe(
          Effect.map((a) => new Blob([b64Bytes(a.data)], { type: a.mime })),
        ))
      const url = URL.createObjectURL(blob)
      get.addFinalizer(() => URL.revokeObjectURL(url))
      return url
    }),
  ).pipe(Atom.setIdleTTL("1 minute")),
)

export const attachmentUrlAtom = (hostId: string, f: Pick<AttachmentRef, "id" | "name">) => urlAtom({ host: hostId, id: f.id, name: f.name })

const textAtom = Atom.family((key: FileKey) =>
  Atom.make(
    callRpc(key.host, "attachments.get", { id: AttachmentId.make(key.id), name: key.name }).pipe(Effect.map((a) => new TextDecoder().decode(b64Bytes(a.data)))),
  ).pipe(Atom.setIdleTTL("5 minutes")),
)

export const attachmentTextAtom = (hostId: string, f: { readonly id: string; readonly name: string }) => textAtom({ host: hostId, id: f.id, name: f.name })
