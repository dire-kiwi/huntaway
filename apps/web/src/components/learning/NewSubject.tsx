// HE-130: New subject (docs/plan/16-learning.md, The web): its name, what it should cover and what for, and what its
// agent writes its guide from: the code alone, or a Docs document too (HE-137: the guide itself is the board's).
// `learning.create` makes the subject and its thread and starts it; the subject's page opens on it.
import type { HostProject as Project } from "@huntaway/client"
import { ProjectId } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Exit } from "effect"
import { Loader2 } from "lucide-react"
import { useState } from "react"
import { isTagged, useMutation } from "../../state/mutation"
import { navigate } from "../../state/route"
import { Button, ErrorBox, Field, Help, Input, Modal, ModalFooter, Select, SUBMIT_KEYS, Textarea } from "../ui"
import { guideSlug } from "./learning"

/** `projects`: the ones it can be in (one, from a project's Learn page; the profile's, from the profile's). */
export function NewSubjectModal({ projects, onClose }: { projects: ReadonlyArray<Project>; onClose: () => void }) {
  const [projectKey, setProjectKey] = useState(() => (projects[0] ? `${projects[0].host_id}:${projects[0].id}` : ""))
  const project = projects.find((p) => `${p.host_id}:${p.id}` === projectKey)
  const [name, setName] = useState("")
  const [scope, setScope] = useState("")
  const [existing, setExisting] = useState(false)
  const [guide, setGuide] = useState("")
  const [{ busy, error, failure }, create] = useMutation("learning.create")
  const slug = guideSlug(guide)
  const ready = !!project && name.trim() !== "" && (!existing || slug !== "") && !busy
  const submit = () => {
    if (!ready) return
    void create(project.host_id, {
      subject: { project_id: ProjectId.make(project.id), name: name.trim(), scope: scope.trim(), guide: existing ? slug : null },
    }).then((exit) => {
      if (Exit.isSuccess(exit)) navigate({ name: "learn", projectId: project.id, subject: exit.value.id })
    })
  }
  const said = isTagged(failure, "Conflict") ? `${project?.name ?? "The project"} has a subject called that already.` : error
  return (
    <Modal title="New subject" onClose={onClose} onSubmit={submit} width="max-w-lg">
      <div className="space-y-4">
        {projects.length > 1 && (
          <Field label="Project">
            <Select value={projectKey} onChange={setProjectKey} aria-label="Project" className="w-full">
              {projects.map((p) => (
                <option key={`${p.host_id}:${p.id}`} value={`${p.host_id}:${p.id}`}>
                  {p.name}
                </option>
              ))}
            </Select>
          </Field>
        )}
        <Field
          label="Name"
          help="One part of the project, small enough to learn in a few sittings: “Roadbook: the language”, not “Roadbook”. Its thread is called this too."
        >
          <Input autoFocus value={name} onChange={(e) => setName(e.target.value)} placeholder="Roadbook: the language" />
        </Field>
        <Field
          label="What it should cover, and what for"
          help="In your own words: what's in and what's out, and what you want to be able to do afterwards. The agent proposes objectives from it, and you can correct them before it writes anything."
        >
          <Textarea
            rows={4}
            value={scope}
            onChange={(e) => setScope(e.target.value)}
            placeholder="I want to read and write charts, and review what agents write. Not the viewer."
          />
        </Field>
        <div className="space-y-2">
          <div className="flex items-center gap-1.5">
            <span className="text-xs font-medium text-muted">Docs to work from</span>
            <Help label="Docs to work from">
              The agent writes the subject&apos;s guide from the code and publishes it on the subject&apos;s page: what it does, how it works, the real files in
              editors, and the objectives. If a Docs document already covers the subject, give its link or its slug: the agent reads it first and works from it.
            </Help>
          </div>
          <div className="flex flex-wrap gap-1.5" role="radiogroup" aria-label="Docs to work from">
            {[
              { on: false, label: "The code alone" },
              { on: true, label: "A Docs document too" },
            ].map((o) => (
              <button
                key={o.label}
                type="button"
                role="radio"
                aria-checked={existing === o.on}
                onClick={() => setExisting(o.on)}
                className={clsx(
                  "rounded-full border px-3 py-1 text-[12.5px]",
                  existing === o.on ? "border-accent bg-accent/15 text-fg" : "border-line text-muted hover:text-fg",
                )}
              >
                {o.label}
              </button>
            ))}
          </div>
          {existing && (
            <Input
              aria-label="The document's link or slug"
              value={guide}
              onChange={(e) => setGuide(e.target.value)}
              placeholder="A link to the document, or its slug"
            />
          )}
        </div>
        <ModalFooter className="space-y-3">
          {said && <ErrorBox>{said}</ErrorBox>}
          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={onClose}>
              Cancel
            </Button>
            <Button variant="primary" disabled={!ready} onClick={submit} title={`Make it and start its thread (${SUBMIT_KEYS})`}>
              {busy && <Loader2 size={13} className="animate-spin" />} Start learning
            </Button>
          </div>
        </ModalFooter>
      </div>
    </Modal>
  )
}
