// HE-130: the Learn pages (docs/plan/16-learning.md, The web). A project's lists its subjects, each learnt on its own
// in its own thread: how many of its objectives are solid, shaky and new, when it was last sat, its guide, its status,
// and Continue. New subject is here. A profile's lists every one of its projects' subjects, and (HE-135) its subjects
// of no project, which are made there. Only while the `learning` experiment is on (Settings → Experiments): the host
// refuses every `learning.*` call while it's off.
import { useAtomValue } from "@effect/atom-react"
import { experimentsAtom, query, type HostProject as Project } from "@huntaway/client"
import { ProfileId, ProjectId, type LearningSubject } from "@huntaway/contracts"
import { clsx } from "clsx"
import { BookOpen, GraduationCap, Plus } from "lucide-react"
import { useState, type ReactNode } from "react"
import { useBoard } from "../../state/board"
import { navigate } from "../../state/route"
import { useProfileName, useProject } from "../boardHelpers"
import { Ago, Button, Help, Loading, MenuButton, RunningDot } from "../ui"
import { guideRoute, LEVEL_SAID, levelsText, STATUS_SAID } from "./learning"
import { NewSubjectModal } from "./NewSubject"

/** `/p/<project>/learn`: the project's subjects. */
export function ProjectLearnPage({ projectId }: { projectId: string }) {
  const project = useProject(projectId)
  const [adding, setAdding] = useState(false)
  const on = useAtomValue(experimentsAtom, (e) => e.includes("learning"))
  return (
    <LearnFrame
      crumb={
        <button className="no-drag text-[12.5px] text-muted hover:text-fg" onClick={() => navigate({ name: "board", projectId })}>
          {project?.name ?? "Project"}
        </button>
      }
      action={
        on &&
        project && (
          <Button size="sm" variant="primary" className="no-drag" onClick={() => setAdding(true)}>
            <Plus size={13} /> New subject
          </Button>
        )
      }
    >
      {!on ? (
        <ExperimentOff />
      ) : !project ? (
        <div className="text-muted">Loading the project…</div>
      ) : (
        <Subjects host={project.host_id} payload={{ project_id: ProjectId.make(project.id) }} onNew={() => setAdding(true)} />
      )}
      {adding && project && <NewSubjectModal projects={[project]} onClose={() => setAdding(false)} />}
    </LearnFrame>
  )
}

/** `/profile/<name>/learn`: the profile's subjects, of its projects and of no project (HE-135), on each host it's on. */
export function ProfileLearnPage({ profile }: { profile: string }) {
  const profiles = useBoard((s) => s.profiles)
  const projects = useBoard((s) => s.projects)
  const on = useAtomValue(experimentsAtom, (e) => e.includes("learning"))
  const [adding, setAdding] = useState(false)
  const own = profiles.filter((p) => p.name === profile)
  const theirs = projects.filter((p) => own.some((o) => o.host_id === p.host_id && o.id === p.profile_id))
  return (
    <LearnFrame
      crumb={
        <button className="no-drag text-[12.5px] text-muted hover:text-fg" onClick={() => navigate({ name: "profile", profile })}>
          {profile}
        </button>
      }
      action={
        on &&
        own.length > 0 && (
          <Button size="sm" variant="primary" className="no-drag" onClick={() => setAdding(true)}>
            <Plus size={13} /> New subject
          </Button>
        )
      }
    >
      {!on ? (
        <ExperimentOff />
      ) : (
        own.map((p) => (
          <Subjects key={`${p.host_id}:${p.id}`} host={p.host_id} payload={{ profile_id: ProfileId.make(p.id) }} withProject onNew={() => setAdding(true)} />
        ))
      )}
      {adding && <NewSubjectModal projects={theirs} profiles={own} onClose={() => setAdding(false)} />}
    </LearnFrame>
  )
}

function LearnFrame({ crumb, action, children }: { crumb: ReactNode; action: ReactNode; children: ReactNode }) {
  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="drag flex h-12 shrink-0 items-center gap-3 border-b border-line px-5 narrow:px-3">
        <MenuButton />
        {crumb}
        <span className="text-faint">/</span>
        <h1 className="flex items-center gap-1.5 text-[14px] font-semibold">
          <GraduationCap size={15} className="text-accent" /> Learn
        </h1>
        <Help label="Learn" className="no-drag">
          An agent teaches you one subject, then questions you on it, one question at a time, until the board&apos;s rule says you know it. A subject is a part
          of a project, where each answer is checked against the code, or anything else you&apos;d like to learn (from the profile&apos;s Learn page), where
          it&apos;s checked against sources the agent reads. Each subject has its own thread and record, so you can stop and carry on later, and learn several
          at once.
        </Help>
        <div className="ml-auto">{action}</div>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto max-w-3xl space-y-3 p-6 narrow:p-3">{children}</div>
      </div>
    </div>
  )
}

function ExperimentOff() {
  return (
    <div className="rounded-xl border border-dashed border-line p-6 text-center text-[13px] text-muted">
      Learning is an experiment. Switch it on in{" "}
      <button className="text-accent hover:underline" onClick={() => navigate({ name: "settings", tab: "experiments" })}>
        Settings → Experiments
      </button>
      .
    </div>
  )
}

/** One host's subjects, of a project or of a profile. */
function Subjects({
  host,
  payload,
  withProject = false,
  onNew,
}: {
  host: string
  payload: { project_id: ProjectId } | { profile_id: ProfileId }
  withProject?: boolean | undefined
  onNew: () => void
}) {
  const result = useAtomValue(query("learning.subjects", host, payload))
  return (
    <Loading result={result}>
      {(subjects) =>
        subjects.length === 0 ? (
          <div className="rounded-xl border border-dashed border-line p-6 text-center text-[13px] text-muted">
            No subjects yet.{" "}
            <button className="text-accent hover:underline" onClick={onNew}>
              New subject
            </button>{" "}
            starts one:{" "}
            {withProject
              ? "a part of one of your projects, or anything else, small enough to learn in a few sittings, such as “how a rocket engine’s turbopump works”."
              : "a part of the project to learn in a few sittings, such as “the language” or “how a chart runs”."}
          </div>
        ) : (
          <ul className="space-y-2.5" aria-label="Subjects">
            {subjects.map((s) => (
              <SubjectRow key={s.id} subject={s} host={host} withProject={withProject} />
            ))}
          </ul>
        )
      }
    </Loading>
  )
}

/** The bar of a subject's objectives by level, solid first. */
export function LevelBar({ levels, className }: { levels: LearningSubject["levels"]; className?: string | undefined }) {
  const total = levels.solid + levels.shaky + levels.new
  return (
    <div className={clsx("flex h-1.5 overflow-hidden rounded-full bg-white/[0.06]", className)} aria-hidden>
      {total > 0 &&
        (["solid", "shaky", "new"] as const).map((l) => <span key={l} className={LEVEL_SAID[l].bar} style={{ width: `${(levels[l] / total) * 100}%` }} />)}
    </div>
  )
}

function SubjectRow({ subject, host, withProject }: { subject: LearningSubject; host: string; withProject: boolean }) {
  const project: Project | undefined = useBoard((s) => s.projects.find((p) => p.host_id === host && p.id === subject.project_id))
  const thread = useBoard((s) => (subject.task_id ? s.tasks[subject.task_id] : undefined))
  const profile = useProfileName({ host_id: host, profile_id: subject.profile_id })
  const status = STATUS_SAID[subject.status]
  // Its page: its project's, or (HE-135) its profile's for a subject of no project.
  const open = () =>
    subject.project_id !== null
      ? navigate({ name: "learn", projectId: subject.project_id, subject: subject.id })
      : profile !== undefined && navigate({ name: "profileLearn", profile, subject: subject.id })
  const asks = thread?.status === "needs_attention"
  return (
    <li className="rounded-xl border border-line bg-panel/60 p-4 narrow:p-3" aria-label={subject.name}>
      <div className="flex items-start gap-3">
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <button className="min-w-0 truncate text-left text-[14px] font-semibold text-fg hover:underline" onClick={open}>
              {subject.name}
            </button>
            <span className={clsx("rounded px-1.5 py-0.5 text-[11px]", status.className)}>{status.text}</span>
            {thread?.running && <RunningDot />}
            {asks && <span className="rounded bg-st-attention/15 px-1.5 py-0.5 text-[11px] text-amber-300">A question is waiting</span>}
          </div>
          {withProject && <div className="mt-0.5 text-[12px] text-faint">{subject.project_id === null ? "No project" : project?.name}</div>}
          {subject.scope && <div className="mt-1 line-clamp-2 text-[12.5px] text-muted">{subject.scope}</div>}
        </div>
        <Button size="sm" variant={asks ? "primary" : "secondary"} onClick={open}>
          {subject.status === "known" ? "Open" : "Continue"}
        </Button>
      </div>
      <LevelBar levels={subject.levels} className="mt-3" />
      <div className="mt-2 flex flex-wrap items-center gap-x-4 gap-y-1 text-[12px] text-muted">
        <span data-testid="levels">{levelsText(subject.levels)}</span>
        <span>
          {subject.last_asked_at ? (
            <>
              Last sat <Ago at={subject.last_asked_at} />
            </>
          ) : (
            "Not sat yet"
          )}
        </span>
        {subject.guide ? (
          <button className="flex items-center gap-1 text-accent hover:underline" onClick={() => navigate(guideRoute(subject.profile_id, subject.guide ?? ""))}>
            <BookOpen size={12} /> Guide
          </button>
        ) : (
          <span className="flex items-center gap-1 text-faint">
            <BookOpen size={12} /> No guide yet
          </span>
        )}
      </div>
    </li>
  )
}
