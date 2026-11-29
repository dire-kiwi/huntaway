// HE-130: a subject's page (docs/plan/16-learning.md, The web): its thread, with its objectives beside it, each with its
// level; one opened lists its questions with the answers given, the marks and the feedback. Where there's no room for
// the column, the objectives are a tab of the thread's. Removing the subject asks first.
import { useAtomValue } from "@effect/atom-react"
import { experimentsAtom, hostHasExperiment, mutate, query } from "@huntaway/client"
import { SubjectId, type LearningObjective, type LearningSubjectDetail, type QuizQuestion } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Exit } from "effect"
import { BookOpen, ChevronRight, Trash2 } from "lucide-react"
import { lazy, Suspense, useState, type ReactNode } from "react"
import { failureOf, isTagged, useAction, useMutation } from "../../state/mutation"
import { navigate } from "../../state/route"
import { useBoard } from "../../state/board"
import { useAvailableConfigs, useProfileName, useProject } from "../boardHelpers"
import { TaskView } from "../task/TaskView"
import { isCodeQuestion, KIND_LABEL, MarkedFeedback, MarkPill } from "../task/thread/QuizCard"
import { HighlightedCode } from "../task/thread/HighlightedCode"
import { Markdown } from "../task/thread/Markdown"
import { Ago, Button, ErrorBox, Help, MenuButton, resultError, resultValue, useConfirm } from "../ui"
import { LevelBar } from "./LearnPage"
import { guideRoute, LEVEL_SAID, levelsText, needsText, STATUS_SAID, subjectRoute } from "./learning"
import { BUILD_MODEL_HELP, BuildModelPicker, hasBuilder } from "./Models"
import { WindowControlsSpace } from "../layout/WindowControls"

// HE-137: the subject's guide, a chunk of its own (its Markdown renderer with it), loaded when its tab is first shown.
const GuideView = lazy(() => import("./guide/GuideView").then((m) => ({ default: m.GuideView })))

/**
 * `/p/<project>/learn/<subject>`, or (HE-135) `/profile/<name>/learn/<subject>` for a subject of no project; and
 * `…/guide/<page>` for its guide (HE-137): `guide` is the page being read, missing on its thread.
 */
export function SubjectPage({
  projectId,
  profile,
  subjectId,
  guide,
}: {
  projectId?: string | undefined
  profile?: string | undefined
  subjectId: string
  guide?: string | undefined
}) {
  const project = useProject(projectId)
  const on = useAtomValue(experimentsAtom, (e) => e.includes("learning"))
  // A subject of no project is on the host its thread is on; with its thread gone, on the first host its profile is on
  // that has Learning (HE-133: the others refuse the call, or haven't it).
  const profileHost = useBoard((s) =>
    profile === undefined
      ? undefined
      : (Object.values(s.tasks).find((t) => t.learning_subject_id === subjectId)?.host_id ??
        s.profiles.find((p) => p.name === profile && hostHasExperiment(s, p.host_id, "learning"))?.host_id),
  )
  const host = project?.host_id ?? profileHost
  const result = useAtomValue(query("learning.subject", host ?? "", { id: SubjectId.make(subjectId) }))
  const detail = resultValue(result)
  const failed = resultError(result)
  const gone = isTagged(failureOf(result), "NotFound")
  const back = () => navigate(projectId !== undefined ? { name: "learn", projectId } : { name: "profileLearn", profile: profile ?? "" })
  /** This page: on its thread, or on its guide at a page of it. */
  const here = (page?: string) => subjectRoute({ projectId, profile }, subjectId, page)
  // The page of the guide last read, to come back to from the thread.
  const [lastPage, setLastPage] = useState(guide ?? "")
  if (guide !== undefined && guide !== lastPage) setLastPage(guide)
  if (on && host && detail && !gone && detail.subject.task_id) {
    const subject = detail.subject
    return (
      <TaskView
        key={subject.task_id}
        taskId={detail.subject.task_id}
        aside={<SubjectAside detail={detail} host={host} />}
        extra={{
          id: "guide",
          shown: guide !== undefined,
          onPick: (own) => navigate(here(own ? lastPage : undefined)),
          content: (
            <Suspense fallback={null}>
              <GuideView host={host} subject={subject} page={guide} onPage={(page) => navigate(here(page))} />
            </Suspense>
          ),
        }}
      />
    )
  }
  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="drag flex h-12 shrink-0 items-center gap-3 border-b border-line px-5 narrow:px-3">
        <MenuButton />
        <button className="no-drag text-[12.5px] text-muted hover:text-fg" onClick={back}>
          {project?.name ?? profile ?? "Project"} · Learn
        </button>
        <span className="text-faint">/</span>
        <h1 className="truncate text-[14px] font-semibold">{detail?.subject.name ?? "Subject"}</h1>
        {on && detail && !gone && guide !== undefined && (
          <button className="no-drag ml-auto text-[12.5px] text-accent hover:underline" onClick={() => navigate(here())}>
            What was asked
          </button>
        )}
        <WindowControlsSpace side="right" className="-mr-5" />
      </header>
      {/* Its thread is gone, and its guide is asked for: the guide alone, to read (there is no agent to ask). */}
      {on && host && detail && !gone && guide !== undefined ? (
        <div className="min-h-0 flex-1">
          <Suspense fallback={null}>
            <GuideView host={host} subject={detail.subject} page={guide} onPage={(page) => navigate(here(page))} />
          </Suspense>
        </div>
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto">
          <div className="mx-auto max-w-xl p-6 text-[13px] text-muted narrow:p-3">
            {!on ? (
              "Learning is an experiment: switch it on in Settings → Experiments."
            ) : gone ? (
              <>
                This subject isn&apos;t there any more.{" "}
                <button className="text-accent hover:underline" onClick={back}>
                  Back to the Learn page
                </button>
              </>
            ) : failed !== null ? (
              <ErrorBox>{failed}</ErrorBox>
            ) : !detail || !host ? (
              "Loading the subject…"
            ) : (
              <>
                <p className="mb-4">Its thread was deleted: what was asked and answered is kept here.</p>
                <SubjectAside detail={detail} host={host} />
              </>
            )}
          </div>
        </div>
      )}
    </div>
  )
}

/** The column beside the thread: the subject, its objectives and their questions, and Remove. */
export function SubjectAside({ detail, host }: { detail: LearningSubjectDetail; host: string }) {
  const { subject, objectives, questions } = detail
  const status = STATUS_SAID[subject.status]
  const current = objectives.filter((o) => !o.retired)
  const retired = objectives.filter((o) => o.retired)
  const finals = questions.filter((q) => q.final)
  const [, run] = useAction()
  const { ask, dialog } = useConfirm()
  const profileName = useProfileName({ host_id: host, profile_id: subject.profile_id })
  const remove = () =>
    ask({
      title: `Remove ${subject.name}?`,
      body: (
        <>
          <p>Its thread, its objectives and every question asked on it are deleted. The other subjects are left as they are.</p>
          {subject.guide_at != null && <p>Its guide, and what you asked on it, go with it.</p>}
        </>
      ),
      action: "Remove",
      danger: true,
      onConfirm: () =>
        run(mutate("learning.remove", host, { id: subject.id })).then((exit) => {
          // Back to its Learn page: its project's, or its profile's for a subject of no project.
          if (Exit.isSuccess(exit)) {
            if (subject.project_id !== null) navigate({ name: "learn", projectId: subject.project_id })
            else if (profileName !== undefined) navigate({ name: "profileLearn", profile: profileName })
            else navigate({ name: "home" })
          }
          return exit
        }),
    })
  return (
    <div className="space-y-4 p-4" data-testid="subject-aside">
      <div className="space-y-2">
        <div className="flex items-center gap-2">
          <span className="min-w-0 flex-1 truncate text-[14px] font-semibold text-fg" title={subject.name}>
            {subject.name}
          </span>
          <span className={clsx("shrink-0 rounded px-1.5 py-0.5 text-[11px]", status.className)}>{status.text}</span>
        </div>
        <LevelBar levels={subject.levels} />
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-[12px] text-muted">
          <span>{levelsText(subject.levels)}</span>
          <span>
            {subject.last_asked_at ? (
              <>
                Last sat <Ago at={subject.last_asked_at} />
              </>
            ) : (
              "Not sat yet"
            )}
          </span>
          {subject.guide_at != null && (
            <button
              className="flex items-center gap-1 text-accent hover:underline"
              onClick={() => navigate(subjectRoute({ projectId: subject.project_id ?? undefined, profile: profileName }, subject.id, ""))}
            >
              <BookOpen size={12} /> Guide
            </button>
          )}
          {subject.guide && (
            <button
              className="flex items-center gap-1 text-faint hover:text-accent hover:underline"
              title="The Docs document it refers to"
              onClick={() => navigate(guideRoute(subject.profile_id, subject.guide ?? ""))}
            >
              <BookOpen size={12} /> Docs
            </button>
          )}
        </div>
        <BuildModel subject={subject} host={host} />
        {subject.scope && (
          <details className="text-[12.5px]">
            <summary className="cursor-pointer text-faint hover:text-muted">What it covers</summary>
            <div className="mt-1 whitespace-pre-wrap text-muted">{subject.scope}</div>
          </details>
        )}
        {subject.summary && (
          <div className="rounded-md border border-line bg-white/[0.02] px-3 py-2 text-[12.5px]">
            <div className="mb-1 text-[11.5px] text-faint">{subject.status === "known" ? "How you finished" : "Where you stopped"}</div>
            <Markdown text={subject.summary} />
          </div>
        )}
      </div>
      <Section title="Objectives">
        {current.length === 0 ? (
          <div className="text-[12.5px] text-faint">None yet: the agent proposes them at the first sitting.</div>
        ) : (
          current.map((o) => <ObjectiveRow key={o.id} objective={o} questions={questions} />)
        )}
      </Section>
      {finals.length > 0 && (
        <Section title="Final task">
          {finals.map((q) => (
            <QuestionRow key={q.id} question={q} />
          ))}
        </Section>
      )}
      {retired.length > 0 && (
        <details>
          <summary className="cursor-pointer text-[11px] font-semibold tracking-wide text-faint uppercase hover:text-muted">Retired ({retired.length})</summary>
          <div className="mt-2 space-y-1 opacity-70">
            {retired.map((o) => (
              <ObjectiveRow key={o.id} objective={o} questions={questions} />
            ))}
          </div>
        </details>
      )}
      <div className="border-t border-line pt-3">
        <Button size="sm" variant="ghost" onClick={remove} className="text-red-300 hover:text-red-200">
          <Trash2 size={12} /> Remove subject
        </Button>
      </div>
      {dialog}
    </div>
  )
}

/**
 * HE-134: the model the subject's guide and questions are built on, which its thread's next run builds with. (The
 * thread's own model is beside its message box, as any thread's.) Nothing for a subject whose thread is gone, or runs on
 * an agent that takes no builder.
 */
function BuildModel({ subject, host }: { subject: LearningSubjectDetail["subject"]; host: string }) {
  const thread = useBoard((s) => (subject.task_id ? s.tasks[subject.task_id] : undefined))
  const project = useProject(subject.project_id)
  const available = useAvailableConfigs(host, subject.profile_id, project)
  // The config its thread runs on: its own, else the first its project (or, in no project, its profile) offers, as its launch picks.
  const config = available.find((c) => c.id === thread?.claude_config_id) ?? available[0]
  const [{ error }, update] = useMutation("learning.update")
  if (!thread || !hasBuilder(config)) return null
  return (
    <div className="space-y-1">
      <div className="flex items-center gap-1.5 text-[12px] text-muted">
        <span className="shrink-0">Guide and questions</span>
        <BuildModelPicker
          value={subject.build_model ?? ""}
          commitOnBlur
          className="h-6 min-w-0 flex-1 rounded-md border border-line bg-transparent px-1 text-[11.5px] text-muted outline-none hover:border-line-strong hover:bg-white/5"
          onChange={(m) => void update(host, { id: subject.id, patch: { build_model: m || null } })}
        />
        <Help label="Guide and questions">{BUILD_MODEL_HELP} A change applies from the thread&apos;s next turn.</Help>
      </div>
      {error !== null && <div className="text-[11.5px] text-red-400">Couldn&apos;t change the model: {error}</div>}
    </div>
  )
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section aria-label={title} className="space-y-1">
      <h2 className="text-[11px] font-semibold tracking-wide text-faint uppercase">{title}</h2>
      {children}
    </section>
  )
}

/** Where an objective is: a place in the code, or for a subject of no project often a link, which opens. */
function Ref({ text }: { text: string }) {
  const box = "rounded bg-white/[0.05] px-1 py-0.5 font-mono text-[11px]"
  return /^https?:\/\/\S+$/.test(text) ? (
    <a href={text} target="_blank" rel="noreferrer" className={clsx(box, "break-all text-accent hover:underline")}>
      {text}
    </a>
  ) : (
    <code className={clsx(box, "text-muted")}>{text}</code>
  )
}

/** An objective with its level; opened, where it is in the code (or its sources), what it still needs, and its questions. */
function ObjectiveRow({ objective, questions }: { objective: LearningObjective; questions: ReadonlyArray<QuizQuestion> }) {
  const [open, setOpen] = useState(false)
  const level = LEVEL_SAID[objective.level]
  const asked = questions.filter((q) => q.objectives.includes(objective.id) && !q.final)
  return (
    <div className="rounded-md border border-transparent hover:border-line data-[open=true]:border-line" data-open={open}>
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
        className="flex w-full items-start gap-2 rounded-md px-2 py-1.5 text-left text-[12.5px] hover:bg-white/[0.03]"
      >
        <ChevronRight size={12} className={clsx("mt-1 shrink-0 text-faint transition-transform", open && "rotate-90")} />
        <span className="mt-px shrink-0 font-mono text-[11.5px] text-faint">O{objective.number}</span>
        <span className="min-w-0 flex-1 text-fg">
          {objective.text}
          {!objective.core && <span className="ml-1.5 text-[11px] text-faint">(extra)</span>}
        </span>
        <span className={clsx("shrink-0 rounded px-1.5 py-0.5 text-[11px]", level.pill)}>{level.text}</span>
      </button>
      {open && (
        <div className="space-y-2 px-2 pb-2 pl-7 text-[12px]">
          {objective.needs && <div className="text-muted">Needs {needsText(objective.needs)}.</div>}
          {objective.refs.length > 0 && (
            <div className="flex flex-wrap gap-1">
              {objective.refs.map((r) => (
                <Ref key={r} text={r} />
              ))}
            </div>
          )}
          {asked.length === 0 ? (
            <div className="text-faint">Not asked yet.</div>
          ) : (
            asked.map((q) => <QuestionRow key={q.id} question={q} counts={objective.counting.includes(q.id)} />)
          )}
        </div>
      )}
    </div>
  )
}

/** A question asked: its kind, its mark, the prompt, what was answered, and once marked the feedback and the answer expected. */
function QuestionRow({ question: q, counts = false }: { question: QuizQuestion; counts?: boolean | undefined }) {
  const code = isCodeQuestion(q)
  return (
    <div className="space-y-1.5 rounded-md border border-line bg-panel/60 p-2.5" aria-label={`Q${q.number}`}>
      <div className="flex items-center gap-1.5 text-[11.5px] text-faint">
        <span className="font-mono text-muted">Q{q.number}</span>
        <span>· {KIND_LABEL[q.kind]}</span>
        {q.hinted && <span>· hinted</span>}
        {counts && <span title="It counts towards the objective's level">· counts</span>}
        {q.mark ? (
          <MarkPill mark={q.mark} hinted={q.hinted} />
        ) : (
          <span className="ml-auto">{q.answer === null ? "waiting for your answer" : "waiting for the mark"}</span>
        )}
      </div>
      <div className="text-[12.5px]">
        <Markdown text={q.prompt} code />
      </div>
      {q.answer !== null && (
        <div>
          <div className="mb-0.5 text-[11px] text-faint">Your answer</div>
          {code && q.answer !== "I don't know" ? (
            <HighlightedCode text={q.answer} lang={q.language} className="text-[11.5px]" />
          ) : (
            <div className="rounded border-l-2 border-line-strong bg-white/[0.03] px-2 py-1 whitespace-pre-wrap text-muted">{q.answer}</div>
          )}
        </div>
      )}
      {q.mark && q.mark !== "unanswered" && <MarkedFeedback question={q} code={code} />}
      {q.asked_at && (
        <div className="text-[11px] text-faint">
          Asked <Ago at={q.asked_at} />
        </div>
      )}
    </div>
  )
}
