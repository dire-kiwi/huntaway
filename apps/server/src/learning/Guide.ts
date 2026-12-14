import { Context, Effect, FileSystem, Layer, Path, Result, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { awaitsAnswer, fileRefText, GUIDE_BEFORE_MAX, GUIDE_QUESTION_MAX, GUIDE_QUOTE_MAX, GuideCommentId, Invalid, Unavailable } from "@huntaway/contracts"
import type { GuideAnchor, GuideComment, GuideFileRef, LearningGuide, NewGuideQuestion, SubjectId, Task } from "@huntaway/contracts"
import { LanguageServers } from "../lsp/LanguageServers.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { Runs } from "../runs/Runs.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { GuideFiles } from "./GuideFiles.ts"
import { GuideRepo } from "./GuideRepo.ts"
import type { NewPage } from "./GuideRepo.ts"
import { checkPage, GUIDE_DIR, homeOf, MAX_PAGES, orderPages, pagePathOf, titleOf, wordsIn } from "./guideText.ts"
import type { PageText } from "./guideText.ts"
import { learningEnabled, learningEvent, SubjectNotFound } from "./Learning.ts"
import { LearningRepo } from "./LearningRepo.ts"
import type { StoredSubject } from "./LearningRepo.ts"
import { NOT_A_LEARNING_THREAD, numberOf, QuizRefused } from "./Quiz.ts"
import { cid, guideQuestionText } from "./text.ts"

export class CommentNotFound extends Schema.TaggedError<CommentNotFound, { readonly brand: unique symbol }>()("CommentNotFound", { id: Schema.String }) {}
const refuse = (message: string) => Effect.fail(new QuizRefused({ message }))
const NO_THREAD = new Unavailable({ what: "learning thread", reason: "The subject's thread was deleted, so there is no agent to answer" })

const said = (text: string) => {
  const trimmed = text.trim()
  if (trimmed === "") return Effect.fail(new Invalid({ field: "text", reason: "write your question" }))
  if (trimmed.length > GUIDE_QUESTION_MAX) return Effect.fail(new Invalid({ field: "text", reason: `a question is ${GUIDE_QUESTION_MAX} characters at most` }))
  return Effect.succeed(trimmed)
}

export interface PublishInput {
  readonly pages?: ReadonlyArray<string> | undefined
}

export interface AnswerInput {
  readonly comment: string
  readonly answer: string
}

const commentView = (c: GuideComment) => ({
  id: cid(c),
  page: c.page,
  ...(c.anchor.file === undefined
    ? {}
    : { file: fileRefText(c.anchor.file), lines: c.anchor.start === undefined ? null : [c.anchor.start, c.anchor.end ?? c.anchor.start] }),
  quote: c.quote,
  said: c.messages.map((m) => ({ by: m.by, text: m.text })),
})

export class Guide extends Context.Service<Guide>()("huntaway-server/learning/Guide", {
  make: Effect.gen(function* () {
    const subjects = yield* LearningRepo
    const repo = yield* GuideRepo
    const files = yield* GuideFiles
    const servers = yield* LanguageServers
    const runs = yield* Runs
    const dataDir = yield* DataDir
    const db = yield* Db
    const events = yield* Events
    const fs = yield* FileSystem.FileSystem
    const path = yield* Path.Path
    const uuid = (yield* SecureRandom.SecureRandom).uuidV4().pipe(Effect.orDie)
    const on = learningEnabled(yield* HostSettings)
    const changed = (s: StoredSubject) => events.emit(learningEvent(s))

    const load = Effect.fnUntraced(function* (id: SubjectId) {
      yield* on
      const found = yield* subjects.subject(id)
      return found === null ? yield* new SubjectNotFound({ id }) : found
    })

    const loadComment = Effect.fnUntraced(function* (id: GuideCommentId) {
      yield* on
      const comment = yield* repo.comment(id)
      const subject = comment === null ? null : yield* subjects.subject(comment.subject_id)
      return comment === null || subject === null ? yield* new CommentNotFound({ id }) : { comment, subject }
    })

    const subjectOf = Effect.fnUntraced(function* (thread: Task, tool: string) {
      yield* on
      const found = thread.task_type === "learning" ? yield* subjects.ofThread(thread.id) : null
      return found === null ? yield* refuse(NOT_A_LEARNING_THREAD(tool)) : found
    })

    const get = Effect.fn("Guide.get")(function* (id: SubjectId): Effect.fn.Return<LearningGuide, SubjectNotFound | Unavailable> {
      const subject = yield* load(id)
      return {
        subject_id: subject.id,
        published_at: subject.guide_at ?? null,
        pages: yield* repo.pages(subject.id),
        comments: yield* repo.comments(subject.id),
      }
    })

    const tell = Effect.fnUntraced(function* (subject: StoredSubject, comment: GuideComment, text: string, again: boolean) {
      if (subject.task_id === null) return
      const { file } = comment.anchor
      const edited =
        file === undefined
          ? false
          : yield* files.roots(subject).pipe(
              Effect.flatMap((roots) => files.edited(roots, file)),
              Effect.orElseSucceed(() => false),
            )
      yield* runs.send(subject.task_id, { text: guideQuestionText(comment, text, again, edited), source: "user" }).pipe(Effect.ignore)
    })

    const ask = Effect.fn("Guide.ask")(function* (id: SubjectId, question: NewGuideQuestion) {
      const subject = yield* load(id)
      if (subject.task_id === null) return yield* NO_THREAD
      const text = yield* said(question.text)
      const quote = question.quote?.trim() ?? ""
      if (quote.length > GUIDE_QUOTE_MAX) return yield* new Invalid({ field: "quote", reason: "that's a long passage to ask about: select less of it" })
      if (!(yield* repo.pages(subject.id)).some((p) => p.path === question.page))
        return yield* new Invalid({ field: "page", reason: `the guide has no page "${question.page}"` })
      const given = question.anchor ?? {}
      const anchor: GuideAnchor = {
        ...(given.before === undefined ? {} : { before: given.before.slice(-GUIDE_BEFORE_MAX) }),
        ...(given.file === undefined ? {} : { file: given.file }),
        ...(given.start === undefined ? {} : { start: given.start }),
        ...(given.end === undefined ? {} : { end: given.end }),
      }
      const now = yield* nowTimestamp
      const commentId = GuideCommentId.make(yield* uuid)
      const made = yield* db.tx(
        Effect.tap(
          repo.insertComment({ id: commentId, subject_id: subject.id, page: question.page, quote, anchor, messages: [{ by: "user", text, at: now }] }, now),
          () => changed(subject),
        ),
      )
      yield* tell(subject, made, text, false)
      return made
    })

    const write = Effect.fnUntraced(function* (subject: StoredSubject, comment: GuideComment, columns: Partial<Pick<GuideComment, "messages" | "resolved">>) {
      const now = yield* nowTimestamp
      return yield* db.tx(
        Effect.gen(function* () {
          yield* repo.updateComment(comment.id, columns, now)
          yield* changed(subject)
          return (yield* repo.comment(comment.id)) ?? comment
        }),
      )
    })

    const reply = Effect.fn("Guide.reply")(function* (id: GuideCommentId, given: string) {
      const { comment, subject } = yield* loadComment(id)
      if (subject.task_id === null) return yield* NO_THREAD
      const text = yield* said(given)
      const after = yield* write(subject, comment, { messages: [...comment.messages, { by: "user", text, at: yield* nowTimestamp }], resolved: false })
      yield* tell(subject, after, text, true)
      return after
    })

    const resolve = Effect.fn("Guide.resolve")(function* (id: GuideCommentId, resolved: boolean) {
      const { comment, subject } = yield* loadComment(id)
      return yield* write(subject, comment, { resolved })
    })

    const removeComment = Effect.fn("Guide.removeComment")(function* (id: GuideCommentId) {
      const { comment, subject } = yield* loadComment(id)
      yield* db.tx(Effect.andThen(repo.deleteComment(comment.id), changed(subject)))
    })

    const file = Effect.fn("Guide.file")(function* (id: SubjectId, ref: GuideFileRef) {
      return yield* files.read(yield* load(id), ref)
    })
    const saveFile = Effect.fn("Guide.saveFile")(function* (id: SubjectId, ref: GuideFileRef, content: string) {
      return yield* files.save(yield* load(id), ref, content)
    })
    const resetFile = Effect.fn("Guide.resetFile")(function* (id: SubjectId, ref: GuideFileRef) {
      return yield* files.reset(yield* load(id), ref)
    })

    const languageServer = Effect.fn("Guide.languageServer")(function* (id: SubjectId, language: string) {
      const roots = yield* files.roots(yield* load(id))
      return roots.work === null ? yield* NO_THREAD : yield* servers.open(language, { repo: roots.repo ?? roots.work, work: roots.work })
    })

    const markdownIn = (dir: string) =>
      fs.readDirectory(dir, { recursive: true }).pipe(
        Effect.map((names) => names.map((n) => n.split(path.sep).join("/")).filter((n) => n.endsWith(".md"))),
        Effect.orElseSucceed((): ReadonlyArray<string> => []),
      )

    const publish = Effect.fn("Guide.publish")(function* (
      thread: Task,
      input: PublishInput,
    ): Effect.fn.Return<Readonly<Record<string, unknown>>, QuizRefused | Unavailable> {
      const subject = yield* subjectOf(thread, "guide_publish")
      const dir = path.join(dataDir.documents(thread.id), GUIDE_DIR)
      const found = yield* markdownIn(dir)
      const paths = found.flatMap((f) => pagePathOf(f) ?? [])
      if (paths.length === 0)
        return yield* refuse(
          `There are no pages to publish: write each page as a Markdown file in ${GUIDE_DIR}/ in your folder (${GUIDE_DIR}/index.md first), then call guide_publish again`,
        )
      const warnings: Array<string> = found
        .filter((f) => pagePathOf(f) === null)
        .map((f) => `${GUIDE_DIR}/${f} isn't published: a page's name is letters, digits, - and _`)
      const ordered = orderPages(paths, input.pages)
      if (Result.isFailure(ordered)) return yield* refuse(ordered.failure)
      const { pages: order, left } = ordered.success
      if (order.length > MAX_PAGES) return yield* refuse(`A guide has ${MAX_PAGES} pages at most (this has ${order.length})`)
      if (!order.includes("index"))
        warnings.push(`There is no ${GUIDE_DIR}/index.md: a guide opens on its index page (the subject in a paragraph, and what the pages are)`)
      const roots = yield* files.roots(subject).pipe(Effect.catchTag("NotFound", () => refuse("The subject's project is gone")))
      const errors: Array<string> = []
      const pages: Array<NewPage & PageText & { readonly words: number; readonly editors: number }> = []
      for (const page of order) {
        const content = yield* fs.readFileString(path.join(dir, `${page}.md`)).pipe(Effect.orElseSucceed(() => ""))
        const check = checkPage(page, content)
        errors.push(...check.errors)
        warnings.push(...check.warnings)
        for (const { line, block } of check.editors) {
          const at = `${page}.md:${line}`
          const name = fileRefText(block.file)
          const read = yield* Effect.result(files.original(roots, block.file))
          if (Result.isFailure(read)) {
            errors.push(`${at}: ${read.failure._tag === "NotFound" ? `${name} isn't there` : read.failure.reason}`)
            continue
          }
          const count = read.success.content.split("\n").length
          if (block.lines !== null && block.lines.end > count)
            errors.push(`${at}: ${name} has ${count} lines, so lines=${block.lines.start}-${block.lines.end} isn't in it`)
        }
        pages.push({
          path: page,
          title: titleOf(content) ?? page,
          content,
          words: wordsIn(content),
          editors: check.editors.length,
          files: check.editors.map((e) => fileRefText(e.block.file)),
        })
      }
      if (errors.length > 0) return yield* refuse(`Not published. Fix these, then call guide_publish again:\n${errors.map((e) => `- ${e}`).join("\n")}`)
      const now = yield* nowTimestamp
      const moved = yield* db.tx(
        Effect.gen(function* () {
          yield* repo.replacePages(
            subject.id,
            pages.map(({ path: p, title, content }) => ({ path: p, title, content })),
            now,
          )
          const rehomed: Array<{ readonly comment: string; readonly from: string; readonly to: string }> = []
          for (const comment of yield* repo.comments(subject.id)) {
            if (pages.some((p) => p.path === comment.page)) continue
            const to = homeOf(comment, pages)
            if (to === null) continue
            yield* repo.moveComment(comment.id, to)
            rehomed.push({ comment: cid(comment), from: comment.page, to })
          }
          yield* subjects.updateSubject(subject.id, { guide_at: now }, now)
          yield* changed(subject)
          return rehomed
        }),
      )
      return {
        published: pages.length,
        pages: pages.map(({ path: page, title, words, editors }) => ({ page, title, words, editors })),
        ...(left.length === 0 ? {} : { not_published: left.map((p) => `${GUIDE_DIR}/${p}.md (not in pages)`) }),
        ...(moved.length === 0 ? {} : { questions_moved: moved }),
        warnings,
        note: "The user reads it on the subject's page, under Guide. Fix what the warnings say and publish again, or tell the user it's ready.",
      }
    })

    const answer = Effect.fn("Guide.answer")(function* (
      thread: Task,
      input: AnswerInput,
    ): Effect.fn.Return<Readonly<Record<string, unknown>>, QuizRefused | Unavailable> {
      const subject = yield* subjectOf(thread, "guide_answer")
      const number = numberOf("C", input.comment)
      const comment = number === null ? null : yield* repo.commentNumbered(subject.id, number)
      if (comment === null) {
        const waiting = (yield* repo.comments(subject.id)).filter(awaitsAnswer).map(cid)
        return yield* refuse(`The guide has no question ${input.comment}${waiting.length === 0 ? "" : ` (waiting for an answer: ${waiting.join(", ")})`}`)
      }
      const text = input.answer.trim()
      if (text === "") return yield* refuse("guide_answer needs the answer, as the user reads it under the passage (Markdown)")
      yield* write(subject, comment, { messages: [...comment.messages, { by: "agent", text, at: yield* nowTimestamp }] })
      return {
        comment: cid(comment),
        page: comment.page,
        waiting: (yield* repo.comments(subject.id)).filter(awaitsAnswer).map(cid),
        note: "The user sees your answer under that passage of the guide.",
      }
    })

    const brief = Effect.fn("Guide.brief")(function* (thread: Task): Effect.fn.Return<Readonly<Record<string, unknown>>, Unavailable> {
      yield* on
      const subject = thread.task_type === "learning" ? yield* subjects.ofThread(thread.id) : null
      if (subject === null) return {}
      return {
        guide: {
          published_at: subject.guide_at ?? null,
          pages: (yield* repo.pages(subject.id)).map((p) => ({ page: p.path, title: p.title })),
          folder: `${GUIDE_DIR}/ in your folder: a page is ${GUIDE_DIR}/<page>.md, published with guide_publish`,
        },
        guide_questions: (yield* repo.comments(subject.id)).filter(awaitsAnswer).map(commentView),
      }
    })

    return { get, ask, reply, resolve, removeComment, file, saveFile, resetFile, languageServer, publish, answer, brief }
  }),
}) {
  static readonly layer = Layer.effect(Guide, Guide.make)
}
