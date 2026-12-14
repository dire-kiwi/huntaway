import { canRunAgents, mutate, type HostAgentConfig as ClaudeConfig, type HostProfile as Profile } from "@huntaway/client"
import { AgentConfigId, LinkId, type Agent, type Effort, type ProfilePatch, type Reviewer } from "@huntaway/contracts"
import { Effect, Exit } from "effect"
import { KeyRound, Loader2, Plus, Trash2 } from "lucide-react"
import { useMemo, useState } from "react"
import { useBoard } from "../../../state/board"
import { useAction, useMutation } from "../../../state/mutation"
import { defaultAgentHost, profileConfigLabel, profileNames, useShallow } from "../../boardHelpers"
import { AsanaAccount } from "../../task/ExternalLinks"
import { DEFAULT_REVIEWER, ReviewerList, SummarizerList, useReviewerExtras } from "../../task/Reviewers"
import { Button, Field, Input, Modal, ModalFooter, Toggle, ToggleField, useConfirm } from "../../ui"
import { ConfigPicker } from "../ClaudeConfigs"
import { Group, hostNameOf, MissingHosts, PanelHeading } from "../parts"
import { defaultCloneDir } from "../repoSource"
import { SiteSignInsModal } from "../SiteSignIns"
import { assistantAgent, assistantPicksNow } from "./assistantPick"
import {
  AccessPicker,
  AssistantHostSelect,
  AssistantModelEffort,
  GithubAccountSelect,
  HostSelect,
  OutputStyleInput,
  ThreadConfigSelect,
  TintField,
} from "./profileFields"

export const usesAsana = (p: Pick<Profile, "asana_enabled"> | undefined): boolean => p?.asana_enabled !== false

export function ProfilesPanel() {
  const [, deleteProfile] = useMutation("profiles.delete")
  const profiles = useBoard((s) => s.profiles)
  const hosts = useBoard((s) => s.hosts)
  const claudeConfigs = useBoard((s) => s.claudeConfigs)
  const [editing, setEditing] = useState<{ host: string; profile?: Profile; name?: string } | null>(null)
  const [signIns, setSignIns] = useState<Profile | null>(null)
  const names = useMemo(() => profileNames(profiles), [profiles])
  const online = hosts.filter((h) => canRunAgents(h))
  const agentHost = defaultAgentHost(hosts)
  const confirm = useConfirm()
  return (
    <section>
      <PanelHeading
        title="Profiles"
        description="A board of its own for each kind of work (work, personal), with its own projects and agent settings."
        help="Profiles are set up on each host and appear together by name. Each picks which of its host's agent configs (Claude Code, Codex or an ACP agent) its agents use; with more than one, new tasks ask which."
      >
        <Button size="sm" disabled={!agentHost} onClick={() => agentHost && setEditing({ host: agentHost })}>
          <Plus size={13} /> Add profile
        </Button>
      </PanelHeading>
      <div className="mt-5 space-y-3">
        {names.map((name) => {
          const rows = profiles.filter((p) => p.name === name)
          return (
            <div key={name} className="rounded-xl border border-line">
              <div className="border-b border-line px-4 py-2.5 text-[13px] font-medium">{name}</div>
              {rows.map((p) => (
                <div key={`${p.host_id}:${p.id}`} className="flex items-center gap-3 px-4 py-2.5">
                  <div className="w-28 shrink-0 truncate text-[12px] text-muted">{hostNameOf(hosts, p.host_id)}</div>
                  <div className="min-w-0 flex-1 truncate text-[11.5px] text-faint">
                    {[
                      profileConfigLabel({ claudeConfigs }, p),
                      p.default_model,
                      p.github_account && `GitHub: ${p.github_account}`,
                      p.clone_dir && `clones into ${p.clone_dir}`,
                      !usesAsana(p) ? "Asana off" : p.asana_user && `Asana: ${p.asana_user}`,
                      p.assistant_host && `assistant on ${hostNameOf(hosts, p.assistant_host)}`,
                      p.agent_access.length > 0 && `agents from ${p.agent_access.includes("*") ? "every profile" : p.agent_access.join(", ")} can use it`,
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </div>
                  <Button size="sm" variant="ghost" title="Usernames and passwords the board types into sites in a Space" onClick={() => setSignIns(p)}>
                    <KeyRound size={12} /> Site sign-ins
                  </Button>
                  <Button size="sm" variant="ghost" onClick={() => setEditing({ host: p.host_id, profile: p })}>
                    Edit
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    title="Delete"
                    onClick={() =>
                      confirm.ask({
                        title: `Delete profile ${p.name}`,
                        body: `Delete profile "${p.name}" on ${hostNameOf(hosts, p.host_id)}, with all its projects and tasks there?`,
                        action: "Delete profile",
                        danger: true,
                        onConfirm: () => deleteProfile(p.host_id, { id: p.id }),
                      })
                    }
                  >
                    <Trash2 size={13} />
                  </Button>
                </div>
              ))}
              <MissingHosts hosts={online.filter((h) => !rows.some((p) => p.host_id === h.id))} onAdd={(host) => setEditing({ host, name })} />
            </div>
          )
        })}
      </div>
      {editing && (
        <Modal title={editing.profile ? `Edit profile on ${hostNameOf(hosts, editing.host)}` : "Add profile"} onClose={() => setEditing(null)}>
          <ProfileForm hostId={editing.host} initial={editing.profile} name={editing.name} onDone={() => setEditing(null)} onCancel={() => setEditing(null)} />
        </Modal>
      )}
      {signIns && <SiteSignInsModal profile={signIns} hostName={hostNameOf(hosts, signIns.host_id)} onClose={() => setSignIns(null)} />}
      {confirm.dialog}
    </section>
  )
}

export function ProfileForm({
  hostId,
  initial,
  name: presetName,
  onDone,
  onCancel,
}: {
  hostId: string
  initial?: Profile | undefined
  name?: string | undefined
  onDone: () => void
  onCancel?: (() => void) | undefined
}) {
  const hosts = useBoard(useShallow((s) => s.hosts.filter((h) => canRunAgents(h))))
  const [f, setF] = useState(() => ({
    host: hostId,
    name: initial?.name ?? presetName ?? "",
    dir: "~/.claude",
    configIds: (initial?.claude_config_ids ?? []) as ReadonlyArray<string>,
    model: initial?.default_model ?? "",
    outputStyle: initial?.default_output_style ?? "",
    access: initial?.agent_access ?? [],
    github: initial?.github_account ?? "",
    cloneDir: initial?.clone_dir ?? "",
    asana: usesAsana(initial),
    limitWait: !!initial?.limit_wait,
    limitSwitch: !!initial?.limit_switch,
    reviewers: (initial?.reviewers ?? []) as ReadonlyArray<Reviewer>,
    summarizers: (initial?.summarizers.length ? initial.summarizers : [DEFAULT_REVIEWER]) as ReadonlyArray<Reviewer>,
    mergeApproval: !!initial?.merge_approval,
    prApproval: !!initial?.require_pr_approval,
    telemetry: !!initial?.telemetry,
    telemetryTitles: initial?.telemetry_titles ?? true,
    assistantHost: initial?.assistant_host ?? "",
    assistantConfig: initial?.assistant_config_id ?? "",
    threadsConfig: initial?.threads_config_id ?? "",
    tint: undefined as string | null | undefined,
    assistantPicks: { model: initial?.assistant_model ?? "", effort: initial?.assistant_effort ?? null, agent: null as Agent | undefined | null },
  }))
  const set = <K extends keyof typeof f>(k: K, v: (typeof f)[K]) => setF((s) => ({ ...s, [k]: v }))
  const liveProfile = useBoard((s) => s.profiles.find((p) => p.host_id === initial?.host_id && p.id === initial?.id))
  const [{ busy, error: err }, run] = useAction()
  const assistantHosts = useBoard(useShallow((s) => s.hosts.filter((h) => !h.local && h.connected)))
  const onBoardHost = useBoard((s) => !!s.hosts.find((h) => h.id === f.host)?.local)
  const placing = onBoardHost && (assistantHosts.length > 0 || !!initial?.assistant_host)
  const hostConfigs = useBoard(useShallow((s) => s.claudeConfigs.filter((c) => c.host_id === f.host)))
  const hostModel = useBoard((s) => s.hostSettings[f.host]?.default_model)
  const reviewExtras = useReviewerExtras(f.host)
  const pick = hostConfigs.length > 0
  const ownConfigs = f.configIds.map((id) => hostConfigs.find((c) => c.id === id)).filter((c): c is ClaudeConfig => !!c)
  const threadPick = (id: string): AgentConfigId | null => (ownConfigs.some((c) => c.id === id) ? AgentConfigId.make(id) : null)
  const assistantNow = assistantAgent(ownConfigs, threadPick(f.assistantConfig))
  const savedAgent = assistantAgent(
    (initial?.claude_config_ids ?? []).flatMap((id) => hostConfigs.filter((c) => c.id === id)),
    initial?.assistant_config_id,
  )
  const { model: assistantModel, effort: assistantEffort } = assistantPicksNow(
    { ...f.assistantPicks, agent: f.assistantPicks.agent === null ? savedAgent : f.assistantPicks.agent },
    assistantNow,
  )
  const pickAssistant = (fields: { model?: string; effort?: Effort | null }) =>
    set("assistantPicks", { model: assistantModel, effort: assistantEffort, ...fields, agent: assistantNow })

  const submit = (): void => {
    if (busy) return
    const save = Effect.gen(function* () {
      const ids = pick
        ? f.configIds.map((id) => AgentConfigId.make(id))
        : [(yield* mutate("configs.create", f.host, { config: { name: f.name.trim(), config_dir: f.dir.trim() } })).id]
      const fields = {
        default_model: f.model || null,
        default_output_style: f.outputStyle.trim() || null,
        claude_config_ids: ids,
        agent_access: f.access,
        github_account: f.github || null,
        clone_dir: f.cloneDir.trim() || null,
        asana_enabled: f.asana,
        limit_wait: f.limitWait,
        limit_switch: f.limitSwitch,
        reviewers: f.reviewers,
        summarizers: f.summarizers,
        merge_approval: f.mergeApproval,
        require_pr_approval: f.prApproval,
        ...(f.tint !== undefined ? { tint: f.tint } : {}),
        ...(placing ? { assistant_host: f.assistantHost ? LinkId.make(f.assistantHost) : null } : {}),
        ...(pick
          ? {
              assistant_config_id: threadPick(f.assistantConfig),
              assistant_model: assistantModel.trim() || null,
              assistant_effort: assistantEffort,
              threads_config_id: threadPick(f.threadsConfig),
            }
          : {}),
      }
      if (initial) {
        const patch: ProfilePatch = { name: f.name.trim(), ...fields, telemetry: f.telemetry, telemetry_titles: f.telemetryTitles }
        yield* mutate("profiles.update", initial.host_id, { id: initial.id, patch })
      } else yield* mutate("profiles.create", f.host, { profile: { name: f.name.trim(), ...fields } })
    })
    void run(save).then((exit) => Exit.isSuccess(exit) && onDone())
  }

  return (
    <div className="space-y-5">
      {!initial && hosts.length > 1 && (
        <Field label="Host">
          <HostSelect value={f.host} onChange={(h) => setF((s) => ({ ...s, host: h, configIds: [] }))} />
        </Field>
      )}
      <Field label="Name">
        <Input value={f.name} placeholder="work / personal" onChange={(e) => set("name", e.target.value)} disabled={!!presetName} />
      </Field>
      <TintField value={f.tint === undefined ? (initial?.tint ?? null) : f.tint} onChange={(v) => set("tint", v)} picked={f.tint !== undefined} />

      <Group title="Agents">
        {pick ? (
          <Field
            label="Agent configs"
            help="The ones its agents can use; projects can pick their own. With more than one, new tasks ask which, starting with the default."
          >
            <ConfigPicker hostId={f.host} value={f.configIds} onChange={(v) => set("configIds", v)} />
          </Field>
        ) : (
          <Field
            label="Claude config directory"
            help={
              <>
                On that host. Saved as a Claude config named after the profile, and passed as <code>CLAUDE_CONFIG_DIR</code>, so it has its own login, settings
                and history.
              </>
            }
          >
            <Input className="font-mono text-[12px]" value={f.dir} onChange={(e) => set("dir", e.target.value)} />
          </Field>
        )}
        <Field label="Default model" help="The model its agents run, unless a project or a thread has its own. Blank follows the host's agent defaults.">
          <Input value={f.model} placeholder="claude default" onChange={(e) => set("model", e.target.value)} />
        </Field>
        <Field
          label="Output style"
          help={
            <>
              How its Claude agents write their replies (Claude Code&apos;s <code>/output-style</code>: Explanatory, Learning, or a style of yours), unless a
              project has its own or a task picks one with <code>/output-style</code>. Review threads keep Claude Code&apos;s. Blank follows Claude Code&apos;s
              settings. Codex has no output styles.
            </>
          }
        >
          <OutputStyleInput value={f.outputStyle} placeholder="Claude Code's settings" onChange={(v) => set("outputStyle", v)} />
        </Field>
        {pick && ownConfigs.length > 0 && (
          <div className="grid grid-cols-2 items-start gap-3">
            <Field
              label="Assistant agent"
              help={
                <>
                  The config the assistant and its routines start a conversation with (Claude Code, Codex or an ACP agent), and the model and effort for that
                  agent. A thread that has started keeps its agent until you send <code>/new</code> in it.
                </>
              }
            >
              <ThreadConfigSelect configs={ownConfigs} value={threadPick(f.assistantConfig) ?? ""} onChange={(v) => set("assistantConfig", v)} />
              <AssistantModelEffort
                hostId={f.host}
                config={ownConfigs.find((c) => c.id === threadPick(f.assistantConfig)) ?? ownConfigs[0]}
                model={assistantModel}
                effort={assistantEffort ?? ""}
                inherited={[f.model, hostModel]}
                onModel={(m) => pickAssistant({ model: m })}
                onEffort={(e) => pickAssistant({ effort: e })}
              />
            </Field>
            <Field
              label="Threads agent"
              help={
                <>
                  The config the pens thread and each pen&apos;s own thread start a conversation with. A thread that has started keeps its agent until you send{" "}
                  <code>/new</code> in it.
                </>
              }
            >
              <ThreadConfigSelect configs={ownConfigs} value={threadPick(f.threadsConfig) ?? ""} onChange={(v) => set("threadsConfig", v)} />
            </Field>
          </div>
        )}
        <div className="space-y-2.5">
          <span className="block text-xs font-medium text-muted">When a config runs out of usage</span>
          <ToggleField
            checked={f.limitWait}
            onChange={(v) => set("limitWait", v)}
            label="Wait for the limit to reset, then carry on"
            help="A task whose agent runs out waits in In progress until the limit resets and then carries on, and a task started on a config that's out waits for it too. Off, it needs your attention, and offers to carry on once the limit resets."
          />
          <ToggleField
            checked={f.limitSwitch}
            onChange={(v) => set("limitSwitch", v)}
            label="Start new tasks on the next config with room"
            help="A task that hasn't started yet starts on the next of its configs (of the same agent) that isn't out, instead of its own."
          />
        </div>
      </Group>

      <Group title="GitHub and Asana">
        <Field
          label="GitHub account"
          help="The account its agents act as on GitHub through their gh tools (pull requests, issues, the API, pushes over HTTPS), from gh's logins on this host. Projects can pick their own."
        >
          <GithubAccountSelect
            hostId={f.host}
            value={f.github}
            onChange={(v) => set("github", v)}
            inherit={(active) => `gh's active account${active ? ` (${active})` : ""}`}
          />
        </Field>
        <Field label="Clone folder" help="Where Add project's GitHub tab clones repositories on this host, each into a folder named after it.">
          <Input
            className="font-mono text-[12px]"
            value={f.cloneDir}
            placeholder={defaultCloneDir(f.name)}
            onChange={(e) => set("cloneDir", e.target.value)}
            spellCheck={false}
          />
        </Field>
        <div className="space-y-1.5">
          <ToggleField
            checked={f.asana}
            onChange={(v) => set("asana", v)}
            label="Link tasks to Asana tasks"
            help="Finds the Asana tasks you link tasks to, with a personal access token kept on this host. Off, the board leaves Asana out of this profile's tasks; a token it has is kept for when it's turned on again."
          />
          {f.asana && initial && <AsanaAccount hostId={f.host} profile={liveProfile ?? initial} />}
          {f.asana && !initial && <span className="block text-xs text-faint">Connect it with a personal access token once the profile is created.</span>}
        </div>
      </Group>

      <Group title="Review and merging" help="What its projects do, unless a project chooses its own in its Review and Pull requests settings.">
        <Field label="Reviewers" help="Who reviews the tasks of its projects, each in a thread of its own.">
          <ReviewerList
            hostId={f.host}
            configs={hostConfigs}
            models={{ profile: f.model }}
            value={f.reviewers}
            onChange={(v) => set("reviewers", v)}
            extras={reviewExtras}
          />
        </Field>
        <Field
          label="Summarizers"
          help="Who summarises a task's changes once its review passes, each in a thread of its own. Give them different skills or prompts to compare which summarises best; a quick, cheap model is usually enough."
        >
          <SummarizerList
            hostId={f.host}
            configs={hostConfigs}
            models={{ profile: f.model }}
            value={f.summarizers}
            onChange={(v) => set("summarizers", v)}
            skills={reviewExtras?.skills}
          />
        </Field>
        <ToggleField
          checked={f.mergeApproval}
          onChange={(v) => set("mergeApproval", v)}
          label="Approve each merge first"
          help="A task moved to Ready for merge has its agent summarize what will be merged, and merges only once you approve it in its thread. Off, its agent merges without asking you first."
        />
        <ToggleField
          checked={f.prApproval}
          onChange={(v) => set("prApproval", v)}
          label="Require GitHub approval before Ready for merge"
          help="A task can only be moved to Ready for merge once its pull request has an approving review on GitHub."
        />
      </Group>

      <Group title="Access">
        <Field
          label="Agents from other profiles"
          help="Agents in these profiles can list, read, create and change this profile's projects and tasks with their board tools. Tasks they create here run with this profile's agent configs."
        >
          <AccessPicker own={f.name.trim()} value={f.access} onChange={(v) => set("access", v)} />
        </Field>
        {placing && (
          <Field
            label="Assistant host"
            help={
              <>
                <span className="block">
                  Where the profile&apos;s assistant runs: another machine linked over SSH keeps its credentials, and its agents, off this one. That host needs
                  a profile of the same name.
                </span>
                <span className="block">
                  Let its agents use this board in Settings → Hosts, so it can create and message tasks here. Its routines are that host&apos;s too: those made
                  on this one don&apos;t run while it&apos;s there.
                </span>
              </>
            }
          >
            <AssistantHostSelect value={f.assistantHost} onChange={(v) => set("assistantHost", v)} />
          </Field>
        )}
        {initial && (
          <div className="space-y-2.5">
            <ToggleField
              checked={f.telemetry}
              onChange={(v) => set("telemetry", v)}
              label="Send this profile's tasks to telemetry"
              help="Its tasks' runs, costs, prompts, reviews and merges go to the ClickHouse set up in the host's Telemetry settings, if it has one: ids, keys, models, tools, counts and times, never prompts, messages, tool input or output, or diffs. Off, nothing about its tasks is sent."
            />
            {f.telemetry && <Toggle checked={f.telemetryTitles} onChange={(v) => set("telemetryTitles", v)} label="Include task titles" />}
          </div>
        )}
      </Group>

      <ModalFooter className="space-y-3">
        {err && <div className="text-xs text-red-400">{err}</div>}
        <div className="flex justify-end gap-2">
          {onCancel && (
            <Button variant="ghost" onClick={onCancel}>
              Cancel
            </Button>
          )}
          <Button variant="primary" disabled={!f.name.trim() || busy} onClick={submit}>
            {busy && <Loader2 size={13} className="animate-spin" />} {initial ? "Save" : "Create profile"}
          </Button>
        </div>
      </ModalFooter>
    </div>
  )
}
