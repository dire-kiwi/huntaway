import { describe, expect, it } from "@effect/vitest"
import { Deferred, Effect } from "effect"
import { Atom } from "effect/reactivity"
import { type Item, type Task, TaskId, type ThreadMessage } from "@huntaway/contracts"
import {
  applyThreadMessage,
  type ComposerDraft,
  draftWithQueued,
  emptyThreadView,
  olderPage,
  PAGE_ITEMS,
  reloadThread,
  sendingAtom,
  sendMessage,
  threadAtom,
  threadPreviewAtom,
  unqueueMessage,
  WINDOW_ITEMS,
} from "../src/index.ts"
import { fakeHost } from "./fakeHost.ts"
import { fakeThread, message } from "./fakeThread.ts"
import { task } from "./fixtures.ts"
import { mount, registryFor, until } from "./registry.ts"

const T1 = TaskId.make("task-1")
const replies = (n: number, from = 0): ReadonlyArray<Item> => Array.from({ length: n }, (_, i) => message(`m${from + i}`, `Reply ${from + i}`))
const texts = (items: ReadonlyArray<Item> | undefined): ReadonlyArray<string> => (items ?? []).map((i) => ("text" in i ? i.text : i.id))
const preview = (offset: number, text: string, item_id = "stream:1"): ThreadMessage => ({ type: "preview", thread_id: T1, seq: 0, item_id, offset, text })

const setup = (items: ReadonlyArray<Item> = []) =>
  Effect.gen(function* () {
    const host = yield* fakeHost("host-a")
    const thread = fakeThread(host, T1, items)
    const registry = yield* registryFor(host)
    const ref = { host_id: host.id, task_id: T1 }
    yield* mount(registry, threadAtom(ref))
    return { host, thread, registry, ref }
  })

describe("threadAtom & preview", () => {
  it.effect("streams window, live updates, unknown events, drops, cache resume, and previews", () =>
    Effect.gen(function* () {
      const { thread, registry, ref } = yield* setup(replies(3))
      yield* mount(registry, threadPreviewAtom(ref))
      const first = yield* until(registry, threadAtom(ref), (v) => v.snap !== null)
      expect([texts(first.snap?.items), thread.watches]).toEqual([["Reply 0", "Reply 1", "Reply 2"], [undefined]])
      yield* thread.emit({ type: "item.added", item: message("m3", "Reply 3") })
      const next = yield* until(registry, threadAtom(ref), (v) => v.snap?.items.length === 4)
      expect([texts(next.snap?.items).at(-1), next.snap?.items[0] === first.snap?.items[0]]).toEqual(["Reply 3", true])
      yield* thread.emit({ type: "item.updated", item_id: "m1", patch: { text: "Reply 1, edited" } })
      const edited = yield* until(registry, threadAtom(ref), (v) => v.snap?.seq === 2)
      expect(texts(edited.snap?.items)).toEqual(["Reply 0", "Reply 1, edited", "Reply 2", "Reply 3"])

      yield* thread.send(preview(0, "Hel"))
      yield* thread.send(preview(3, "lo"))
      yield* thread.send(preview(3, "lo, world"))
      yield* until(registry, threadPreviewAtom(ref), (p) => p?.text === "Hello, world")
      expect(registry.get(threadAtom(ref))).toBe(edited)
      yield* thread.send(preview(0, "Next", "stream:2"))
      yield* until(registry, threadPreviewAtom(ref), (p) => p?.text === "Next")
      yield* thread.emit({ type: "item.added", item: message("m4", "Next one") })
      yield* until(registry, threadPreviewAtom(ref), (p) => p === null)

      yield* thread.send({ type: "thread.renamed", thread_id: T1, seq: 4 })
      const counted = yield* until(registry, threadAtom(ref), (v) => v.unknown === 1)
      expect(counted.snap?.seq).toBe(4)

      yield* thread.drop
      yield* thread.emit({ type: "item.added", item: message("m5", "Reply 5") })
      const back = yield* until(registry, threadAtom(ref), (v) => v.snap?.seq === 5)
      expect([texts(back.snap?.items).at(-1), thread.watches]).toEqual(["Reply 5", [undefined, 4]])

      registry.refresh(reloadThread(ref))
      yield* thread.emit({ type: "item.added", item: message("m6", "Reply 6") })
      const reopened = yield* until(registry, threadAtom(ref), (v) => v.snap?.seq === 6)
      expect([texts(reopened.snap?.items).at(-1), thread.watches]).toEqual(["Reply 6", [undefined, 4, 5]])
    }).pipe(Effect.scoped),
  )

  it.effect("pages older items on demand and updates items inside loaded pages", () =>
    Effect.gen(function* () {
      const { thread, registry, ref } = yield* setup(replies(WINDOW_ITEMS + PAGE_ITEMS + 100))
      const first = yield* until(registry, threadAtom(ref), (v) => v.snap !== null)
      expect([first.snap?.start, first.snap?.items.length]).toEqual([PAGE_ITEMS + 100, WINDOW_ITEMS])
      const older = olderPage(ref)
      yield* mount(registry, older)
      registry.set(older, undefined)
      const paged = yield* until(registry, threadAtom(ref), (v) => v.snap?.start === 100 && !v.loading)
      expect([texts(paged.snap?.items)[0], paged.snap?.items.length]).toEqual(["Reply 100", WINDOW_ITEMS + PAGE_ITEMS])
      registry.set(older, undefined)
      const whole = yield* until(registry, threadAtom(ref), (v) => v.snap?.start === undefined && !v.loading)
      expect([texts(whole.snap?.items)[0], thread.pages]).toEqual(["Reply 0", [PAGE_ITEMS + 100, 100]])
      registry.set(older, undefined)
      yield* until(registry, older, (r) => r._tag === "Success" && !r.waiting)
      expect(thread.pages).toEqual([PAGE_ITEMS + 100, 100])
      yield* thread.emit({ type: "item.updated", item_id: "m2", patch: { text: "An old one, edited" } })
      const after = yield* until(registry, threadAtom(ref), (v) => v.snap?.seq === 1)
      expect(texts(after.snap?.items)[2]).toBe("An old one, edited")
    }).pipe(Effect.scoped),
  )

  it.effect("fails cleanly on missing task and ignores events before snapshot", () =>
    Effect.gen(function* () {
      expect(applyThreadMessage(emptyThreadView, { type: "item.added", thread_id: T1, seq: 1, item: message("m0", "x") })).toBe(emptyThreadView)
      const host = yield* fakeHost("host-a")
      fakeThread(host, T1)
      const registry = yield* registryFor(host)
      const ref = { host_id: host.id, task_id: "task-gone" }
      yield* mount(registry, threadAtom(ref))
      const failed = yield* until(registry, threadAtom(ref), (v) => v.failed !== null)
      expect(failed.snap).toBeNull()
    }).pipe(Effect.scoped),
  )
})

describe("sendMessage & unqueueMessage", () => {
  const sendSetup = Effect.gen(function* () {
    const { host, registry, ref } = yield* setup()
    const answer = yield* Deferred.make<Task>()
    host.on("tasks.send", () => Deferred.await(answer))
    const draft = Atom.make<ComposerDraft | null>({ text: "Fix the footer", files: [{ id: "f1", name: "a.png", path: "/x/attachments/f1/a.png" }] }).pipe(
      Atom.keepAlive,
    )
    return { host, registry, ref, answer, draft }
  })

  it.effect("strips sent portion from draft, outlives unmounted composer, and preserves draft on failure", () =>
    Effect.gen(function* () {
      const { host, registry, ref, answer, draft } = yield* sendSetup
      const send = sendMessage(ref)
      const sent = registry.get(draft)
      registry.set(send, { body: "Fix the footer\n\nAttached files:\n- /x/attachments/f1/a.png", sent: sent?.text ?? "", files: sent?.files ?? [], draft })
      yield* until(registry, sendingAtom(ref), (n) => n === 1)
      expect(host.calls.filter(([m]) => m === "tasks.send")).toEqual([
        ["tasks.send", { id: T1, text: "Fix the footer\n\nAttached files:\n- /x/attachments/f1/a.png" }],
      ])
      registry.set(draft, { text: "Fix the footer\n\nand the header", files: sent?.files ?? [] })
      yield* Deferred.succeed(answer, task())
      yield* until(registry, sendingAtom(ref), (n) => n === 0)
      expect(registry.get(draft)).toEqual({ text: "and the header", files: [] })

      const s2 = yield* sendSetup
      const send2 = sendMessage(s2.ref)
      const unmount = s2.registry.mount(send2)
      s2.registry.set(send2, { body: "Fix the footer", sent: "Fix the footer", files: [], draft: s2.draft })
      yield* until(s2.registry, sendingAtom(s2.ref), (n) => n === 1)
      unmount()
      yield* Deferred.succeed(s2.answer, task())
      yield* until(s2.registry, sendingAtom(s2.ref), (n) => n === 0)
      expect(s2.registry.get(s2.draft)).toEqual({ text: "", files: [{ id: "f1", name: "a.png", path: "/x/attachments/f1/a.png" }] })

      const s3 = yield* sendSetup
      s3.host.on("tasks.send", () => Effect.fail({ _tag: "Conflict" }))
      const send3 = sendMessage(s3.ref)
      s3.registry.set(send3, { body: "Fix the footer", sent: "Fix the footer", files: [], draft: s3.draft })
      yield* until(s3.registry, send3, (r) => r._tag === "Failure")
      expect([s3.registry.get(s3.draft)?.text, s3.registry.get(sendingAtom(s3.ref))]).toEqual(["Fix the footer", 0])
    }).pipe(Effect.scoped),
  )

  it.effect("prepends unqueued message and files to draft", () =>
    Effect.gen(function* () {
      const { host, registry, ref } = yield* setup()
      host.on("tasks.dropQueued", () => Effect.succeed(task({ queued_message: "Queued one\n\nAttached files:\n- /x/attachments/f2/b.txt" })))
      const draft = Atom.make<ComposerDraft | null>({ text: "Typed", files: [] }).pipe(Atom.keepAlive)
      const unqueue = unqueueMessage(ref)
      registry.set(unqueue, draft)
      yield* until(registry, unqueue, (r) => r._tag === "Success")
      expect(registry.get(draft)).toEqual({ text: "Queued one\n\nTyped", files: [{ id: "f2", name: "b.txt", path: "/x/attachments/f2/b.txt" }] })
      expect(host.calls.filter(([m]) => m === "tasks.dropQueued")).toEqual([["tasks.dropQueued", { id: T1 }]])
      expect(draftWithQueued(null, "")).toBeNull()
      expect(draftWithQueued(null, "Queued")).toEqual({ text: "Queued", files: [] })
    }).pipe(Effect.scoped),
  )
})
