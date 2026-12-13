import { Cause, Effect, Exit, Option, Predicate, Schema, Stream, SubscriptionRef } from "effect"
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity"
import {
  applyEvent,
  HostId,
  type ItemPage,
  type Preview,
  previewAfter,
  type Snapshot,
  type Task,
  TaskId,
  ThreadEvent,
  type ThreadMessage,
  type ThreadPreview,
  type ThreadSnapshot,
  type Unavailable,
  withPage,
} from "@huntaway/contracts"
import { afterSend, type AttachmentRef, splitAttachments } from "../logic.ts"
import { callRpc, type CallError } from "../rpc.ts"
import { HostClient } from "../session/HostClient.ts"
import { HostSession } from "../session/HostSession.ts"
import { hostRuntime } from "../session/sessions.ts"

export interface ThreadRef {
  readonly host_id: string
  readonly task_id: string
}

export const WINDOW_ITEMS = 300
export const PAGE_ITEMS = 200

export interface ThreadView {
  readonly snap: Snapshot | null
  readonly loading: boolean
  readonly failed: string | null
  readonly unknown: number
}

export const emptyThreadView: ThreadView = { snap: null, loading: false, failed: null, unknown: 0 }

const isKnown = Schema.is(ThreadEvent)
const isSnapshotMessage = (m: ThreadMessage): m is ThreadSnapshot => m.type === "snapshot" && "items" in m
const isPreviewMessage = (m: ThreadMessage): m is ThreadPreview => m.type === "preview" && "offset" in m

export const applyThreadMessage = (view: ThreadView, message: ThreadMessage): ThreadView => {
  if (isSnapshotMessage(message)) {
    const snap: Snapshot = {
      thread: message.thread,
      items: message.items,
      requests: message.requests,
      seq: message.seq,
      ...(message.start === undefined ? {} : { start: message.start }),
      ...(message.context === undefined ? {} : { context: message.context }),
    }
    return { ...view, snap, failed: null }
  }
  if (isPreviewMessage(message)) return view
  const unknown = isKnown(message) ? view.unknown : view.unknown + 1
  const snap = view.snap === null ? null : applyEvent(view.snap, message)
  return snap === view.snap && unknown === view.unknown ? view : { ...view, snap, unknown }
}

const withOlderPage = (snap: Snapshot, page: ItemPage): Snapshot => {
  const items = new Map(snap.items.map((i) => [i.id, i]))
  const requests = new Map(snap.requests.map((r) => [r.id, r]))
  return withPage(snap, {
    ...page,
    items: page.items.map((i) => items.get(i.id) ?? i),
    requests: page.requests.map((r) => requests.get(r.id) ?? r),
  })
}

const ending = (cause: Cause.Cause<unknown>): "interrupted" | { readonly final: string } | { readonly error: string } => {
  if (Cause.hasInterruptsOnly(cause)) return "interrupted"
  const error = Option.getOrUndefined(Cause.findErrorOption(cause))
  if (Predicate.isTagged(error, "NotFound")) return { final: "This task isn't on its host any more." }
  if (Predicate.isTagged(error, "Unauthorized") || Predicate.isTagged(error, "Forbidden")) return { final: "This board's token can't read the thread." }
  return { error: error instanceof Error ? error.message : Cause.pretty(cause) }
}

interface Live {
  readonly view: SubscriptionRef.SubscriptionRef<ThreadView>
  readonly preview: SubscriptionRef.SubscriptionRef<Preview | null>
  readonly older: Effect.Effect<void, CallError<"threads.page">>
  readonly onSnapshot: (snap: Snapshot) => void
}

const applyTo = (live: Live, message: ThreadMessage): Effect.Effect<void> =>
  Effect.andThen(
    SubscriptionRef.updateSome(live.view, (v) => {
      const next = applyThreadMessage(v, message)
      if (next.snap !== null && next.failed === null) live.onSnapshot(next.snap)
      return next === v ? Option.none() : Option.some(next)
    }),
    SubscriptionRef.updateSome(live.preview, (p) => {
      const next = previewAfter(p, message)
      return next === p ? Option.none() : Option.some(next)
    }),
  )

const watchThread = (task: TaskId, live: Live): Effect.Effect<void, never, HostClient | HostSession> =>
  Effect.gen(function* () {
    const client = yield* HostClient
    const session = yield* HostSession
    yield* Effect.yieldNow
    while (true) {
      const { snap } = yield* SubscriptionRef.get(live.view)
      let heard = false
      const exit = yield* client("threads.watch", { task_id: task, limit: WINDOW_ITEMS, ...(snap === null ? {} : { since: snap.seq }) }).pipe(
        Stream.runForEach((message) => {
          heard = true
          return applyTo(live, message)
        }),
        Effect.exit,
      )
      if (Exit.isFailure(exit)) {
        const why = ending(exit.cause)
        if (why === "interrupted") return yield* Effect.interrupt
        if ("final" in why) return yield* SubscriptionRef.update(live.view, (v) => ({ ...v, failed: why.final }))
      }
      yield* session.connected.await
      if (!heard) yield* Effect.sleep("1 second")
    }
  })

const refKey = (ref: ThreadRef): string => `${ref.host_id}\u0000${ref.task_id}`
const parseKey = (key: string) => {
  const [host_id = "", task_id = ""] = key.split("\u0000")
  return { host_id, task_id, host: HostId.make(host_id), task: TaskId.make(task_id) }
}

const threadCacheAtom = Atom.make(() => new Map<string, Snapshot>()).pipe(Atom.keepAlive)

const rememberThread = (cache: Map<string, Snapshot>, key: string, snap: Snapshot): void => {
  cache.delete(key)
  cache.set(key, snap)
  const oldest = cache.size > 20 ? cache.keys().next() : undefined
  if (oldest !== undefined && oldest.done !== true) cache.delete(oldest.value)
}

const liveByKey = Atom.family((key: string) => {
  const { host, task } = parseKey(key)
  return hostRuntime(host)
    .atom((get) =>
      Effect.gen(function* () {
        const client = yield* HostClient
        const cache = get.once(threadCacheAtom)
        const cached = cache.get(key)
        const view = yield* SubscriptionRef.make<ThreadView>(cached === undefined ? emptyThreadView : { ...emptyThreadView, snap: cached })
        const preview = yield* SubscriptionRef.make<Preview | null>(null)
        const onSnapshot = (snap: Snapshot) => rememberThread(cache, key, snap)
        const older = Effect.gen(function* () {
          const before = yield* SubscriptionRef.modify(view, (v): readonly [number | undefined, ThreadView] =>
            v.loading || v.snap?.start === undefined || v.snap.start === 0 ? [undefined, v] : [v.snap.start, { ...v, loading: true }],
          )
          if (before === undefined) return
          const page = yield* client("threads.page", { task_id: task, before, limit: PAGE_ITEMS }).pipe(
            Effect.onError(() => SubscriptionRef.update(view, (v) => ({ ...v, loading: false }))),
          )
          yield* SubscriptionRef.update(view, (v) => {
            const snap = v.snap === null ? null : withOlderPage(v.snap, page)
            if (snap !== null) onSnapshot(snap)
            return { ...v, loading: false, snap }
          })
        })
        const live: Live = { view, preview, older, onSnapshot }
        yield* Effect.forkScoped(watchThread(task, live))
        return live
      }),
    )
    .pipe(Atom.setIdleTTL("10 seconds"))
})

const viewByKey = Atom.family((key: string) =>
  hostRuntime(parseKey(key).host).subscriptionRef((get) => Effect.map(get.result(liveByKey(key)), (live) => live.view)),
)
const previewByKey = Atom.family((key: string) =>
  hostRuntime(parseKey(key).host).subscriptionRef((get) => Effect.map(get.result(liveByKey(key)), (live) => live.preview)),
)

const failure = (cause: Cause.Cause<unknown>): string => {
  const error = Option.getOrUndefined(Cause.findErrorOption(cause))
  return Predicate.isTagged(error, "Unavailable") && Predicate.hasProperty(error, "reason") && typeof error.reason === "string"
    ? `Its host can't be reached: ${error.reason}`
    : "Its host can't be reached."
}

const threadByKey = Atom.family((key: string) =>
  Atom.make((get): ThreadView => {
    const result = get(viewByKey(key))
    if (AsyncResult.isSuccess(result)) return result.value
    return AsyncResult.isFailure(result) ? { ...emptyThreadView, failed: failure(result.cause) } : emptyThreadView
  }),
)

const threadPreviewByKey = Atom.family((key: string) =>
  Atom.make((get): Preview | null => {
    const result = get(previewByKey(key))
    return AsyncResult.isSuccess(result) ? result.value : null
  }),
)

const olderByKey = Atom.family((key: string) => Atom.fn<void>()((_, get) => Effect.flatMap(get.result(liveByKey(key)), (live) => live.older)))

export const threadAtom = (ref: ThreadRef): Atom.Atom<ThreadView> => threadByKey(refKey(ref))
export const threadPreviewAtom = (ref: ThreadRef): Atom.Atom<Preview | null> => threadPreviewByKey(refKey(ref))
export const olderPage = (ref: ThreadRef): Atom.AtomResultFn<void, void, CallError<"threads.page"> | Unavailable | Cause.NoSuchElementError> =>
  olderByKey(refKey(ref))
export const reloadThread = (ref: ThreadRef): Atom.Atom<unknown> => liveByKey(refKey(ref))

// --- Composer send & unqueue ---

export interface ComposerDraft {
  readonly text: string
  readonly files: ReadonlyArray<AttachmentRef>
}

export interface SendMessage {
  readonly body: string
  readonly sent: string
  readonly files: ReadonlyArray<AttachmentRef>
  readonly draft: Atom.Writable<ComposerDraft | null>
  readonly onSent?: (() => void) | undefined
  readonly queue?: boolean | undefined
}

const draftAfterSend = (draft: ComposerDraft, sent: string, files: ReadonlyArray<AttachmentRef>): ComposerDraft | null => {
  const next = { text: afterSend(draft.text, sent), files: draft.files.filter((f) => !files.some((x) => x.id === f.id)) }
  return next.text.trim() === "" && next.files.length === 0 ? null : next
}

export const draftWithQueued = (draft: ComposerDraft | null, queued: string): ComposerDraft | null => {
  const { text, files } = splitAttachments(queued.trim())
  if (text === "" && files.length === 0) return draft
  const own = draft?.text ?? ""
  return { text: own.trim() ? (text ? `${text}\n\n${own}` : own) : text, files: [...files, ...(draft?.files ?? [])] }
}

const inFlightByKey = Atom.family((_key: string) => Atom.make(0).pipe(Atom.keepAlive))
export const sendingAtom = (ref: ThreadRef): Atom.Atom<number> => inFlightByKey(refKey(ref))

const sendByKey = Atom.family((key: string) => {
  const { host_id, task } = parseKey(key)
  const count = inFlightByKey(key)
  return Atom.fn<SendMessage>()(
    Effect.fnUntraced(function* (message) {
      const registry = yield* AtomRegistry.AtomRegistry
      registry.update(count, (n) => n + 1)
      const updated = yield* callRpc(host_id, "tasks.send", {
        id: task,
        text: message.body,
        ...(message.queue === true ? { queue: true } : {}),
      }).pipe(Effect.ensuring(Effect.sync(() => registry.update(count, (n) => Math.max(0, n - 1)))))
      const draft = registry.get(message.draft)
      if (draft !== null) registry.set(message.draft, draftAfterSend(draft, message.sent, message.files))
      message.onSent?.()
      return updated
    }),
    { concurrent: true },
  ).pipe(Atom.keepAlive)
})

const dropByKey = Atom.family((key: string) => {
  const { host_id, task } = parseKey(key)
  return Atom.fn<Atom.Writable<ComposerDraft | null>>()(
    Effect.fnUntraced(function* (draft) {
      const registry = yield* AtomRegistry.AtomRegistry
      const updated = yield* callRpc(host_id, "tasks.dropQueued", { id: task })
      registry.set(draft, draftWithQueued(registry.get(draft), updated.queued_message ?? ""))
      return updated
    }),
  ).pipe(Atom.keepAlive)
})

export const sendMessage = (ref: ThreadRef): Atom.AtomResultFn<SendMessage, Task, CallError<"tasks.send">> => sendByKey(refKey(ref))
export const unqueueMessage = (ref: ThreadRef): Atom.AtomResultFn<Atom.Writable<ComposerDraft | null>, Task, CallError<"tasks.dropQueued">> =>
  dropByKey(refKey(ref))
