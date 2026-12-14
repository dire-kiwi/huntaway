import { useAtomValue } from "@effect/atom-react"
import { experimentsAtom, hostHasExperiment, query } from "@huntaway/client"
import { ProfileId, ProjectId, type LearningSubject } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Atom } from "effect/reactivity"
import { BookOpen, FileText, GraduationCap, Loader2, Plus } from "lucide-react"
import { useState, type ReactNode } from "react"
import { useBoard } from "../../state/board"
import { navigate } from "../../state/route"
import { useProfileName, useProject } from "../boardHelpers"
import { WindowControlsSpace } from "../layout/WindowControls"
import { Ago, Button, ErrorBox, Help, MenuButton, resultError, resultValue, RunningDot } from "../ui"
import { guideRoute, LEVEL_SAID, levelsText, STATUS_SAID, subjectRoute } from "./learning"
import { NewSubjectModal } from "./NewSubject"

const WHY_WITHOUT = "It's switched off there (its Settings → Experiments), or its Huntaway is older than Learning and needs an update."
const NAMES = new Intl.ListFormat("en", { type: "conjunction" })

interface Source {
  readonly host: string
  readonly of: "project_id" | "profile_id"
  readonly id: string
}

const sourcesKey = (sources: ReadonlyArray<Source>) => sources.map((s) => `${s.host}\n${s.of}\n${s.id}`).join("\n")
const sourcesOf = (key: string): Array<Source> =>
  (key === "" ? [] : key.split("\n")).flatMap((host, i, a) =>
    i % 3 === 0 ? [{ host, of: a[i + 1] === "project_id" ? "project_id" : "profile_id", id: a[i + 2] ?? "" }] : [],
  )
const subjectsQuery = (s: Source) =>
  query("learning.subjects", s.host, s.of === "project_id" ? { project_id: ProjectId.make(s.id) } : { profile_id: ProfileId.make(s.id) })
const subjectsAtom = Atom.family((key: string) => Atom.make((get) => sourcesOf(key).map((s) => [s.host, get(subjectsQuery(s))] as const)))

export function ProjectLearnPage({ projectId }: { projectId: string }) {
  const project = useProject(projectId)
  const [adding, setAdding] = useState(false)
  const on = useAtomValue(experimentsAtom, (e) => e.includes("learning"))
  const hostLearns = useBoard((s) => !!project && hostHasExperiment(s, project.host_id, "learning"))
  const hostName = useBoard((s) => s.hosts.find((h) => h.id === project?.host_id)?.name)
  return (
    <LearnFrame
      crumb={project?.name ?? "Project"}
      onCrumb={() => navigate({ name: "board", projectId })}
      onNew={on && hostLearns && project ? () => setAdding(true) : undefined}
    >
      {!on ? (
        <ExperimentOff />
      ) : !project ? (
        <div className="text-muted">Loading the project…</div>
      ) : !hostLearns ? (
        <div className="rounded-xl border border-dashed border-line p-6 text-center text-[13px] text-muted">
          {project.name} is on {hostName ?? "another host"}, which hasn&apos;t Learning. {WHY_WITHOUT}
        </div>
      ) : (
        <Subjects sources={[{ host: project.host_id, of: "project_id", id: project.id }]} onNew={() => setAdding(true)} />
      )}
      {adding && project && <NewSubjectModal projects={[project]} onClose={() => setAdding(false)} />}
    </LearnFrame>
  )
}

export function ProfileLearnPage({ profile }: { profile: string }) {
  const { profiles, projects, hosts, hostSettings } = useBoard((s) => s)
  const on = useAtomValue(experimentsAtom, (e) => e.includes("learning"))
  const [adding, setAdding] = useState(false)
  const everywhere = profiles.filter((p) => p.name === profile)
  const own = everywhere.filter((p) => hostHasExperiment({ hostSettings }, p.host_id, "learning"))
  const without = everywhere.filter((p) => !own.includes(p)).map((p) => hosts.find((h) => h.id === p.host_id)?.name ?? p.host_id)
  const theirs = projects.filter((p) => own.some((o) => o.host_id === p.host_id && o.id === p.profile_id))
  return (
    <LearnFrame crumb={profile} onCrumb={() => navigate({ name: "profile", profile })} onNew={on && own.length > 0 ? () => setAdding(true) : undefined}>
      {!on ? (
        <ExperimentOff />
      ) : (
        <>
          {own.length > 0 && <Subjects sources={own.map((p) => ({ host: p.host_id, of: "profile_id", id: p.id }))} withProject onNew={() => setAdding(true)} />}
          {without.length > 0 && (
            <p className="px-2 text-center text-[12px] text-faint" data-testid="hosts-without">
              Not shown: {profile}&apos;s subjects on {NAMES.format(without)}, which {without.length === 1 ? "hasn't" : "haven't"} Learning. {WHY_WITHOUT}
            </p>
          )}
        </>
      )}
      {adding && <NewSubjectModal projects={theirs} profiles={own} onClose={() => setAdding(false)} />}
    </LearnFrame>
  )
}

function LearnFrame({ crumb, onCrumb, onNew, children }: { crumb: string; onCrumb: () => void; onNew?: (() => void) | undefined; children: ReactNode }) {
  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="drag flex h-12 shrink-0 items-center gap-3 border-b border-line px-5 narrow:px-3">
        <MenuButton />
        <button className="no-drag text-[12.5px] text-muted hover:text-fg" onClick={onCrumb}>
          {crumb}
        </button>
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
        <div className="ml-auto">
          {onNew && (
            <Button size="sm" variant="primary" className="no-drag" onClick={onNew}>
              <Plus size={13} /> New subject
            </Button>
          )}
        </div>
        <WindowControlsSpace side="right" className="-mr-5" />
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

function Subjects({ sources, withProject = false, onNew }: { sources: ReadonlyArray<Source>; withProject?: boolean; onNew: () => void }) {
  const results = useAtomValue(subjectsAtom(sourcesKey(sources)))
  const hosts = useBoard((s) => s.hosts)
  const failed = results.flatMap(([host, result]) => {
    const error = resultError(result)
    return error === null ? [] : [{ host, error }]
  })
  const read = results.flatMap(([host, result]) => {
    const subjects = resultValue(result)
    return subjects === undefined ? [] : [subjects.map((subject) => ({ host, subject }))]
  })
  const subjects = read.flat()
  const reading = read.length + failed.length < results.length
  return (
    <>
      {subjects.length > 0 ? (
        <ul className="space-y-2.5" aria-label="Subjects">
          {subjects.map(({ host, subject }) => (
            <SubjectRow key={`${host}:${subject.id}`} subject={subject} host={host} withProject={withProject} />
          ))}
        </ul>
      ) : (
        !reading &&
        read.length > 0 && (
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
        )
      )}
      {reading && <Loader2 size={13} className="animate-spin" />}
      {failed.map(({ host, error }) => (
        <ErrorBox key={host}>{results.length > 1 ? `${hosts.find((h) => h.id === host)?.name ?? host}: ${error}` : error}</ErrorBox>
      ))}
    </>
  )
}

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
  const project = useBoard((s) => s.projects.find((p) => p.host_id === host && p.id === subject.project_id))
  const thread = useBoard((s) => (subject.task_id ? s.tasks[subject.task_id] : undefined))
  const profile = useProfileName({ host_id: host, profile_id: subject.profile_id })
  const status = STATUS_SAID[subject.status]
  const open = (guide?: string) =>
    (subject.project_id !== null || profile !== undefined) && navigate(subjectRoute({ projectId: subject.project_id ?? undefined, profile }, subject.id, guide))
  const asks = thread?.status === "needs_attention"
  return (
    <li className="rounded-xl border border-line bg-panel/60 p-4 narrow:p-3" aria-label={subject.name}>
      <div className="flex items-start gap-3">
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <button className="min-w-0 truncate text-left text-[14px] font-semibold text-fg hover:underline" onClick={() => open()}>
              {subject.name}
            </button>
            <span className={clsx("rounded px-1.5 py-0.5 text-[11px]", status.className)}>{status.text}</span>
            {thread?.running && <RunningDot />}
            {asks && <span className="rounded bg-st-attention/15 px-1.5 py-0.5 text-[11px] text-amber-300">A question is waiting</span>}
          </div>
          {withProject && <div className="mt-0.5 text-[12px] text-faint">{subject.project_id === null ? "No project" : project?.name}</div>}
          {subject.scope && <div className="mt-1 line-clamp-2 text-[12.5px] text-muted">{subject.scope}</div>}
        </div>
        <Button size="sm" variant={asks ? "primary" : "secondary"} onClick={() => open()}>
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
        {subject.guide_at ? (
          <button className="flex items-center gap-1 text-accent hover:underline" onClick={() => open("")}>
            <BookOpen size={12} /> Guide
          </button>
        ) : (
          <span className="flex items-center gap-1 text-faint">
            <BookOpen size={12} /> No guide yet
          </span>
        )}
        {subject.guide && (
          <button
            className="flex items-center gap-1 text-faint hover:text-accent hover:underline"
            title="The Docs document it refers to"
            onClick={() => navigate(guideRoute(subject.profile_id, subject.guide ?? ""))}
          >
            <FileText size={12} /> Docs
          </button>
        )}
      </div>
    </li>
  )
}
