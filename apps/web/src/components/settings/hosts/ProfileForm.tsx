import { canRunAgents, type HostAgentConfig as ClaudeConfig, type HostProfile as Profile, mutate } from "@huntaway/client"
import { type Agent, AgentConfigId, type Effort, LinkId, type ProfilePatch, type Reviewer } from "@huntaway/contracts"
import { Effect, Exit } from "effect"
import { Loader2 } from "lucide-react"
import { useState } from "react"
import { useShallow } from "../../boardHelpers"
import { useBoard } from "../../../state/board"
import { useAction } from "../../../state/mutation"
import { defaultCloneDir } from "../repoSource"
import { ConfigPicker } from "../ClaudeConfigs"
import { DEFAULT_REVIEWER, ReviewerList, SummarizerList, useReviewerExtras } from "../../task/Reviewers"
import { Button, Field, Input, ModalFooter, Toggle, ToggleField } from "../../ui"
import { Group } from "../parts"
import { TintField } from "./TintField"
import { AsanaAccount } from "../../task/ExternalLinks"
import { AccessPicker, AssistantHostSelect, AssistantModelEffort, GithubAccountSelect, HostSelect, OutputStyleInput, ThreadConfigSelect } from "./profileFields"
import { assistantAgent, assistantPicksNow } from "./assistantPick"

// Every host takes every field (docs/plan/09-frontend.md), so the old API gates are gone, and a profile's
// summarizers are always a list. A profile has agent configs, never a folder of its own: with none on the host yet, the
// folder typed here is made its first config, named after the profile, as the old server did. Connecting Asana with a
// token is 6.11's `AsanaAccount` (task/ExternalLinks). Its settings are in groups, with what each does behind the ?
// beside its label, as the project settings have theirs (HE-39).

/** Off: the board leaves Asana out of the profile's tasks (task/ExternalLinks' `usesAsana`). */
export const usesAsana = (p: Pick<Profile, "asana_enabled"> | undefined): boolean => p?.asana_enabled !== false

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
  const [host, setHost] = useState(hostId)
  const [name, setName] = useState(initial?.name ?? presetName ?? "")
  const [dir, setDir] = useState("~/.claude")
  const [configIds, setConfigIds] = useState<ReadonlyArray<string>>(initial?.claude_config_ids ?? [])
  const [model, setModel] = useState(initial?.default_model ?? "")
  const [outputStyle, setOutputStyle] = useState(initial?.default_output_style ?? "")
  const [access, setAccess] = useState<ReadonlyArray<string>>(initial?.agent_access ?? [])
  const [github, setGithub] = useState(initial?.github_account ?? "")
  const [cloneDir, setCloneDir] = useState(initial?.clone_dir ?? "")
  const [asana, setAsana] = useState(usesAsana(initial))
  const [limitWait, setLimitWait] = useState(!!initial?.limit_wait)
  const [limitSwitch, setLimitSwitch] = useState(!!initial?.limit_switch)
  const [reviewers, setReviewers] = useState<ReadonlyArray<Reviewer>>(initial?.reviewers ?? [])
  const [summarizers, setSummarizers] = useState<ReadonlyArray<Reviewer>>(initial?.summarizers.length ? initial.summarizers : [DEFAULT_REVIEWER])
  const [mergeApproval, setMergeApproval] = useState(!!initial?.merge_approval)
  const [prApproval, setPrApproval] = useState(!!initial?.require_pr_approval)
  const [telemetry, setTelemetry] = useState(!!initial?.telemetry)
  const [telemetryTitles, setTelemetryTitles] = useState(initial?.telemetry_titles ?? true)
  const [assistantHost, setAssistantHost] = useState(initial?.assistant_host ?? "")
  const [assistantConfig, setAssistantConfig] = useState(initial?.assistant_config_id ?? "")
  // HE-162: what's picked for the assistant, and for which agent (null: the one it started on as saved).
  const [assistantPicks, setAssistantPicks] = useState<{ model: string; effort: Effort | null; agent: Agent | undefined | null }>({
    model: initial?.assistant_model ?? "",
    effort: initial?.assistant_effort ?? null,
    agent: null,
  })
  const [threadsConfig, setThreadsConfig] = useState(initial?.threads_config_id ?? "")
  // undefined until a colour is picked, so the board shows this one only from then.
  const [tint, setTint] = useState<string | null | undefined>(undefined)
  // Its Asana connection is saved as it's changed, so it follows the store rather than the form.
  const liveProfile = useBoard((s) => s.profiles.find((p) => p.host_id === initial?.host_id && p.id === initial?.id))
  const [{ busy, error: err }, run] = useAction()
  // This board's own profiles can run their assistants on a linked host.
  const assistantHosts = useBoard(useShallow((s) => s.hosts.filter((h) => !h.local && h.connected)))
  const onBoardHost = useBoard((s) => !!s.hosts.find((h) => h.id === host)?.local)
  const placing = onBoardHost && (assistantHosts.length > 0 || !!initial?.assistant_host)
  const hostConfigs = useBoard(useShallow((s) => s.claudeConfigs.filter((c) => c.host_id === host)))
  const hostModel = useBoard((s) => s.hostSettings[host]?.default_model)
  const reviewExtras = useReviewerExtras(host)
  // With no configs on the host yet, the directory typed here becomes the first.
  const pick = hostConfigs.length > 0
  // The assistant's and the threads' come from the profile's own configs: one taken off it goes back to the default.
  const ownConfigs = configIds.map((id) => hostConfigs.find((c) => c.id === id)).filter((c): c is ClaudeConfig => !!c)
  const threadPick = (id: string): AgentConfigId | null => (ownConfigs.some((c) => c.id === id) ? AgentConfigId.make(id) : null)
  /** HE-162: the config the assistant starts with (the profile's pick, else its first), whose agent its model is for. */
  const assistantStartsOn = (id: string) => ownConfigs.find((c) => c.id === threadPick(id)) ?? ownConfigs[0]
  const assistantNow = assistantAgent(ownConfigs, threadPick(assistantConfig))
  const savedAgent = assistantAgent(
    (initial?.claude_config_ids ?? []).flatMap((id) => hostConfigs.filter((c) => c.id === id)),
    initial?.assistant_config_id,
  )
  // A model and effort picked for another agent don't carry over, however the agent changed.
  const { model: assistantModel, effort: assistantEffort } = assistantPicksNow(
    { ...assistantPicks, agent: assistantPicks.agent === null ? savedAgent : assistantPicks.agent },
    assistantNow,
  )
  const pickAssistant = (fields: { model?: string; effort?: Effort | null }) =>
    setAssistantPicks({ model: assistantModel, effort: assistantEffort, ...fields, agent: assistantNow })
  const submit = (): void => {
    if (busy) return
    const save = Effect.gen(function* () {
      // With no configs on the host, the folder typed becomes its first, named after the profile.
      const ids = pick
        ? configIds.map((id) => AgentConfigId.make(id))
        : [(yield* mutate("configs.create", host, { config: { name: name.trim(), config_dir: dir.trim() } })).id]
      const fields = {
        default_model: model || null,
        default_output_style: outputStyle.trim() || null,
        claude_config_ids: ids,
        agent_access: access,
        github_account: github || null,
        clone_dir: cloneDir.trim() || null,
        asana_enabled: asana,
        limit_wait: limitWait,
        limit_switch: limitSwitch,
        // The host saves just the defaults as none, which is the same.
        reviewers,
        summarizers,
        merge_approval: mergeApproval,
        require_pr_approval: prApproval,
        ...(tint !== undefined ? { tint } : {}),
        ...(placing ? { assistant_host: assistantHost ? LinkId.make(assistantHost) : null } : {}),
        ...(pick
          ? {
              assistant_config_id: threadPick(assistantConfig),
              assistant_model: assistantModel.trim() || null,
              assistant_effort: assistantEffort,
              threads_config_id: threadPick(threadsConfig),
            }
          : {}),
      }
      if (initial) {
        const patch: ProfilePatch = { name: name.trim(), ...fields, telemetry, telemetry_titles: telemetryTitles }
        yield* mutate("profiles.update", initial.host_id, { id: initial.id, patch })
      } else yield* mutate("profiles.create", host, { profile: { name: name.trim(), ...fields } })
    })
    void run(save).then((exit) => {
      if (Exit.isSuccess(exit)) onDone()
    })
  }
  return (
    <div className="space-y-5">
      {!initial && hosts.length > 1 && (
        <Field label="Host">
          <HostSelect
            value={host}
            onChange={(h) => {
              setHost(h)
              setConfigIds([])
            }}
          />
        </Field>
      )}
      <Field label="Name">
        <Input value={name} placeholder="work / personal" onChange={(e) => setName(e.target.value)} disabled={!!presetName} />
      </Field>
      <TintField value={tint === undefined ? (initial?.tint ?? null) : tint} onChange={setTint} picked={tint !== undefined} />

      <Group title="Agents">
        {pick ? (
          <Field
            label="Agent configs"
            help="The ones its agents can use; projects can pick their own. With more than one, new tasks ask which, starting with the default."
          >
            <ConfigPicker hostId={host} value={configIds} onChange={setConfigIds} />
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
            <Input className="font-mono text-[12px]" value={dir} onChange={(e) => setDir(e.target.value)} />
          </Field>
        )}
        <Field label="Default model" help="The model its agents run, unless a project or a thread has its own. Blank follows the host's agent defaults.">
          <Input value={model} placeholder="claude default" onChange={(e) => setModel(e.target.value)} />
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
          <OutputStyleInput value={outputStyle} placeholder="Claude Code's settings" onChange={setOutputStyle} />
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
              <ThreadConfigSelect configs={ownConfigs} value={threadPick(assistantConfig) ?? ""} onChange={setAssistantConfig} />
              <AssistantModelEffort
                hostId={host}
                config={assistantStartsOn(assistantConfig)}
                model={assistantModel}
                effort={assistantEffort ?? ""}
                inherited={[model, hostModel]}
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
              <ThreadConfigSelect configs={ownConfigs} value={threadPick(threadsConfig) ?? ""} onChange={setThreadsConfig} />
            </Field>
          </div>
        )}
        <div className="space-y-2.5">
          <span className="block text-xs font-medium text-muted">When a config runs out of usage</span>
          <ToggleField
            checked={limitWait}
            onChange={setLimitWait}
            label="Wait for the limit to reset, then carry on"
            help="A task whose agent runs out waits in In progress until the limit resets and then carries on, and a task started on a config that's out waits for it too. Off, it needs your attention, and offers to carry on once the limit resets."
          />
          <ToggleField
            checked={limitSwitch}
            onChange={setLimitSwitch}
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
          <GithubAccountSelect hostId={host} value={github} onChange={setGithub} inherit={(active) => `gh's active account${active ? ` (${active})` : ""}`} />
        </Field>
        <Field label="Clone folder" help="Where Add project's GitHub tab clones repositories on this host, each into a folder named after it.">
          <Input
            className="font-mono text-[12px]"
            value={cloneDir}
            placeholder={defaultCloneDir(name)}
            onChange={(e) => setCloneDir(e.target.value)}
            spellCheck={false}
          />
        </Field>
        <div className="space-y-1.5">
          <ToggleField
            checked={asana}
            onChange={setAsana}
            label="Link tasks to Asana tasks"
            help="Finds the Asana tasks you link tasks to, with a personal access token kept on this host. Off, the board leaves Asana out of this profile's tasks; a token it has is kept for when it's turned on again."
          />
          {asana && initial && <AsanaAccount hostId={host} profile={liveProfile ?? initial} />}
          {asana && !initial && <span className="block text-xs text-faint">Connect it with a personal access token once the profile is created.</span>}
        </div>
      </Group>

      <Group title="Review and merging" help="What its projects do, unless a project chooses its own in its Review and Pull requests settings.">
        <Field label="Reviewers" help="Who reviews the tasks of its projects, each in a thread of its own.">
          <ReviewerList hostId={host} configs={hostConfigs} models={{ profile: model }} value={reviewers} onChange={setReviewers} extras={reviewExtras} />
        </Field>
        <Field
          label="Summarizers"
          help="Who summarises a task's changes once its review passes, each in a thread of its own. Give them different skills or prompts to compare which summarises best; a quick, cheap model is usually enough."
        >
          <SummarizerList
            hostId={host}
            configs={hostConfigs}
            models={{ profile: model }}
            value={summarizers}
            onChange={setSummarizers}
            skills={reviewExtras?.skills}
          />
        </Field>
        <ToggleField
          checked={mergeApproval}
          onChange={setMergeApproval}
          label="Approve each merge first"
          help="A task moved to Ready for merge has its agent summarize what will be merged, and merges only once you approve it in its thread. Off, its agent merges without asking you first."
        />
        <ToggleField
          checked={prApproval}
          onChange={setPrApproval}
          label="Require GitHub approval before Ready for merge"
          help="A task can only be moved to Ready for merge once its pull request has an approving review on GitHub."
        />
      </Group>

      <Group title="Access">
        <Field
          label="Agents from other profiles"
          help="Agents in these profiles can list, read, create and change this profile's projects and tasks with their board tools. Tasks they create here run with this profile's agent configs."
        >
          <AccessPicker own={name.trim()} value={access} onChange={setAccess} />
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
            <AssistantHostSelect value={assistantHost} onChange={setAssistantHost} />
          </Field>
        )}
        {initial && (
          <div className="space-y-2.5">
            <ToggleField
              checked={telemetry}
              onChange={setTelemetry}
              label="Send this profile's tasks to telemetry"
              help="Its tasks' runs, costs, prompts, reviews and merges go to the ClickHouse set up in the host's Telemetry settings, if it has one: ids, keys, models, tools, counts and times, never prompts, messages, tool input or output, or diffs. Off, nothing about its tasks is sent."
            />
            {telemetry && <Toggle checked={telemetryTitles} onChange={setTelemetryTitles} label="Include task titles" />}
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
          <Button variant="primary" disabled={!name.trim() || busy} onClick={submit}>
            {busy && <Loader2 size={13} className="animate-spin" />} {initial ? "Save" : "Create profile"}
          </Button>
        </div>
      </ModalFooter>
    </div>
  )
}
