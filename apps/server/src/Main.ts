import * as NodeHttpServer from "@effect/platform-node/NodeHttpServer"
import * as NodeServices from "@effect/platform-node/NodeServices"
import { Effect, Layer } from "effect"
import { Mac, SecureRandom } from "effect/crypto"
// 6.8: Web Push's cryptography; 6.10: the SHA-256 of a Cua Driver download; 6.5: a signed webhook delivery's.
import { Aead, Cipher, Digest, Kdf, KeyAgreement, Signature } from "effect/crypto"
import { createSocket } from "node:dgram"
import { networkInterfaces } from "node:os"
import { FetchHttpClient, HttpRouter } from "effect/http"
import { RpcServer } from "effect/rpc"
import type { SqlClient } from "effect/sql"
import { createServer } from "node:http"
import {
  // 6.4
  AgentToolsRpcs,
  // 6.9
  AnalyticsRpcs,
  TelemetryRpcs,
  ApprovalRulesRpcs,
  // 6.11
  AsanaRpcs,
  ConfigArchiveRpcs,
  FanoutRpcs,
  GithubRepoRpcs,
  AttachmentRpcs,
  // 6.5
  AutomationRpcs,
  // 6.7
  AssistantRpcs,
  BoardRpcs,
  CheckpointRpcs,
  ConfigRpcs,
  // 6.10: computer use.
  DesktopRpcs,
  // HE-35
  SpacesRpcs,
  // HE-49
  TeleportRpcs,
  GitRpcs,
  HostRpcGroup,
  HubHostRpcs,
  // HE-91
  DeviceRpcs,
  LinkRpcs,
  AdminRpcs,
  SettingsSyncRpcs,
  ToolRpcs,
  PenRpcs,
  PermissionRpcs,
  ProfileRpcs,
  ProjectRpcs,
  PublicRpcs,
  PushRpcs,
  TaskDocumentRpcs,
  TaskRpcs,
  // 6.1
  TerminalRpcs,
  // HE-62
  BrowserRpcs,
  ThreadRpcs,
  WorkflowRpcs,
} from "@huntaway/contracts"
// 6.4: skills and MCP servers.
import { AgentTools } from "./agents/AgentTools.ts"
import { AgentToolsRepo } from "./agents/AgentToolsRepo.ts"
import { BuiltinSkills } from "./agents/BuiltinSkills.ts"
import { ApprovalRules } from "./agents/ApprovalRules.ts"
import { ApprovalRulesRepo } from "./agents/ApprovalRulesRepo.ts"
// 6.5: automations, the scheduler, webhooks and routines.
import { AutomationApprovals } from "./automations/AutomationApprovals.ts"
import { AutomationRepo } from "./automations/AutomationRepo.ts"
import { Automations } from "./automations/Automations.ts"
import { RoutineHost } from "./automations/RoutineHost.ts"
import { Routines } from "./automations/Routines.ts"
import { Scheduler } from "./automations/Scheduler.ts"
import { Webhooks } from "./automations/Webhooks.ts"
import { RpcNdjsonServer, websocketOptions } from "./http/websocket.ts"
import { WebhookRoute } from "./http/webhooks.ts"
import { AutomationHandlers } from "./rpc/automations.ts"
// 6.7: the assistant.
import { Assistant } from "./assistant/Assistant.ts"
import { AssistantHooks } from "./assistant/AssistantHooks.ts"
import { Brief } from "./assistant/Brief.ts"
import { Connections } from "./assistant/Connections.ts"
import { Suggestions } from "./assistant/Suggestions.ts"
import { Google } from "./assistant/Google.ts"
import { Memory } from "./assistant/Memory.ts"
import { Tracked } from "./assistant/Tracked.ts"
import { AssistantHandlers } from "./rpc/assistant.ts"
import { AssistantLaunch } from "./runs/AssistantLaunch.ts"
import { ThreadRepicks } from "./runs/ThreadRepicks.ts"
import { AcpQueriesLive } from "./agents/acp/AcpQueriesLive.ts"
import { AcpQueries } from "./agents/AcpQueries.ts"
import { CodexQueriesLive } from "./agents/codex/CodexQueriesLive.ts"
import { CodexQueries } from "./agents/CodexQueries.ts"
import { ContextMeter } from "./agents/ContextMeter.ts"
import { ContextStatsRepo } from "./agents/ContextStatsRepo.ts"
import { Prompts } from "./agents/Prompts.ts"
import { SideCalls } from "./agents/SideCalls.ts"
import { TitleModel } from "./agents/TitleModel.ts"
import { Titles } from "./agents/Titles.ts"
// 4.8: stack titles.
import { StackTitleRepo } from "./agents/StackTitleRepo.ts"
import { StackTitles } from "./agents/StackTitles.ts"
import { TokenRepo } from "./agents/TokenRepo.ts"
import { Tokens } from "./agents/Tokens.ts"
import { UsageWindow } from "./agents/UsageWindow.ts"
import { WindowPrompt } from "./agents/WindowPrompt.ts"
import { CopyConfig } from "./hosts/CopyConfig.ts"
import { Discovery } from "./hosts/Discovery.ts"
import { Tailscale } from "./hosts/discovery/Tailscale.ts"
import { Udp } from "./hosts/discovery/Udp.ts"
import { HostTools } from "./hosts/HostTools.ts"
import { Hubs } from "./hosts/Hubs.ts"
import { LinkConnections } from "./hosts/LinkConnections.ts"
import { Mesh } from "./hosts/Mesh.ts"
import { LinkRepo } from "./hosts/LinkRepo.ts"
import { Links } from "./hosts/Links.ts"
import { Relay } from "./hosts/Relay.ts"
import { SessionSeal } from "./hosts/SessionSeal.ts"
import { DeviceRepo } from "./hosts/DeviceRepo.ts"
import { Devices } from "./hosts/Devices.ts"
import { SettingsSync } from "./hosts/SettingsSync.ts"
import { SettingsSyncExchange } from "./hosts/SettingsSyncExchange.ts"
import { SettingsSyncRepo } from "./hosts/SettingsSyncRepo.ts"
import { Ssh } from "./hosts/Ssh.ts"
import { Uplink } from "./hosts/Uplink.ts"
import { AssistantHost } from "./hosts/AssistantHost.ts"
import { LinkStreamRoute } from "./http/linkStream.ts"
import { RelayRoute } from "./http/relay.ts"
// 6.3: documents.
// 6.10: computer use.
import { CuaDriver } from "./desktop/CuaDriver.ts"
import { CuaInstall } from "./desktop/CuaInstall.ts"
import { Desktop } from "./desktop/Desktop.ts"
import { DesktopClaims } from "./desktop/DesktopClaims.ts"
import { DesktopOpRepo } from "./desktop/DesktopOpRepo.ts"
import { DesktopTools } from "./desktop/DesktopTools.ts"
import { Docker } from "./spaces/Docker.ts"
import { SignInRepo } from "./spaces/SignInRepo.ts"
import { SignIns } from "./spaces/SignIns.ts"
import { Spaces } from "./spaces/Spaces.ts"
import { Teleport } from "./spaces/Teleport.ts"
import { TeleportRepo } from "./spaces/TeleportRepo.ts"
import { SpacesTools } from "./spaces/SpacesTools.ts"
import { BrowserTools } from "./browser/BrowserTools.ts"
import { HtmlTools } from "./browser/HtmlRender.ts"
import { Browsers } from "./browser/Browsers.ts"
import { ChromeInstall } from "./browser/ChromeInstall.ts"
// HE-89: dictation.
import { Speech } from "./speech/Speech.ts"
import { SpeechEngine } from "./speech/SpeechEngine.ts"
import { ChangesTab } from "./git/ChangesTab.ts"
import { FilesTab } from "./git/FilesTab.ts"
import { CheckpointRepo } from "./git/CheckpointRepo.ts"
import { Checkpoints } from "./git/Checkpoints.ts"
import { branchReader } from "./git/branchNames.ts"
import { Git } from "./git/Git.ts"
import { Gh } from "./github/Gh.ts"
import { GhStacks } from "./github/GhStacks.ts"
import { GithubRemote } from "./github/GithubRemote.ts"
// 6.11: adding a project from GitHub.
import { GithubRepos } from "./github/GithubRepos.ts"
import { GitHubAccessStacked } from "./github/GitHubAccessLive.ts"
import { PrWatch } from "./github/PrWatch.ts"
import { PrWatchRepo } from "./github/PrWatchRepo.ts"
import { PullRequests } from "./github/PullRequests.ts"
import { Restack } from "./git/Restack.ts"
// 6.11: relocation.
import { Relocation } from "./git/Relocation.ts"
import { RelocationRepo } from "./git/RelocationRepo.ts"
import { StatusScripts } from "./git/StatusScripts.ts"
import { TaskBase } from "./git/TaskBase.ts"
import { Worktrees } from "./git/Worktrees.ts"
import { ApiNotFound, BodyLimit, HealthRoute, ResponseCompression, StaticUi } from "./http/routes.ts"
import { Backup } from "./platform/Backup.ts"
import { Changes } from "./platform/Changes.ts"
import { DataDir } from "./platform/DataDir.ts"
import { Db } from "./platform/Db.ts"
import { Events } from "./platform/Events.ts"
import { Identity } from "./platform/Identity.ts"
import { KeyedLock } from "./platform/KeyedLock.ts"
import { Listening } from "./platform/Listening.ts"
import { Migrations } from "./platform/Migrations.ts"
import { Proc } from "./platform/Proc.ts"
import { Secrets } from "./platform/Secrets.ts"
import { ServerConfig } from "./platform/ServerConfig.ts"
import { Board } from "./board/Board.ts"
import { DemoLive } from "./lifecycle/Demo.ts"
import { Reactor } from "./lifecycle/Reactor.ts"
import { McpCallRepo } from "./mcp/McpCallRepo.ts"
import { askRuleWith, cancelledWith, McpHooks } from "./mcp/McpHooks.ts"
import { McpServers } from "./mcp/McpServers.ts"
import { MergeGate } from "./merge/MergeGate.ts"
import { MergedWatcher } from "./merge/MergedWatcher.ts"
import { Merges } from "./merge/Merges.ts"
import { MergeTargets } from "./merge/MergeTargets.ts"
import { InReview } from "./review/InReview.ts"
import { ToolCalls } from "./mcp/ToolCalls.ts"
import { Wait } from "./mcp/Wait.ts"
import { CommandApproval } from "./mcp/wait/CommandApproval.ts"
import { McpCodexRegistered } from "./mcp/transport/codex.ts"
import { McpControlLive, McpControlRegistered } from "./mcp/transport/control.ts"
import { McpHttpRoute } from "./mcp/transport/http.ts"
import { BoardTools } from "./mcp/tools/board.ts"
import { GhTools } from "./mcp/tools/gh.ts"
import { SettingsTools } from "./mcp/tools/settings.ts"
import { Approvals } from "./permissions/Approvals.ts"
import { PermissionRepo } from "./permissions/PermissionRepo.ts"
import { Permissions } from "./permissions/Permissions.ts"
import { Questions } from "./permissions/Questions.ts"
import { UserMessages } from "./permissions/UserMessages.ts"
import { RecoveryLive } from "./lifecycle/Recovery.ts"
import { ReviewRepo } from "./review/ReviewRepo.ts"
import { Reviews } from "./review/Reviews.ts"
import { ReviewStats } from "./review/ReviewStats.ts"
// 6.11: fan-outs.
import { Fanout } from "./review/Fanout.ts"
import { FanoutRepo } from "./review/FanoutRepo.ts"
import { Summaries } from "./review/Summaries.ts"
import { DevServers } from "./runs/DevServers.ts"
import { PortForwards } from "./runs/PortForwards.ts"
import { AgentRequests } from "./runs/AgentRequests.ts"
import { ClaudeOutput } from "./runs/claude/output.ts"
import { CodexOutput } from "./runs/codex/output.ts"
import { LaunchFacts } from "./runs/LaunchFacts.ts"
import { RunDir } from "./runs/RunDir.ts"
import { RunFollower } from "./runs/RunFollower.ts"
import type { RunOutput } from "./runs/RunOutput.ts"
import { RunInput } from "./runs/RunInput.ts"
import { RunRepo } from "./runs/RunRepo.ts"
import { BackgroundWork } from "./runs/BackgroundWork.ts"
import { Compaction } from "./runs/Compaction.ts"
import { RunEnds } from "./runs/RunEnds.ts"
import { SetupThread } from "./runs/SetupThread.ts"
import { TaskDeletion } from "./runs/TaskDeletion.ts"
import { Runs } from "./runs/Runs.ts"
import { RunWaits } from "./runs/RunWaits.ts"
import { TurnHooks } from "./runs/TurnHooks.ts"
import { TaskDocumentRepo } from "./docs/TaskDocumentRepo.ts"
import { TaskDocuments } from "./docs/TaskDocuments.ts"
import { Shim } from "./runs/Shim.ts"
import { AgentConfigRepo } from "./profiles/AgentConfigRepo.ts"
import { AgentConfigs } from "./profiles/AgentConfigs.ts"
// 6.11: Asana, config archives.
import { Asana } from "./profiles/Asana.ts"
import { ConfigArchives } from "./profiles/ConfigArchives.ts"
import { ProfileRepo } from "./profiles/ProfileRepo.ts"
import { ThreadRepick } from "./profiles/ThreadRepick.ts"
import { Profiles } from "./profiles/Profiles.ts"
import { Usage } from "./profiles/Usage.ts"
import { ProjectRepo } from "./projects/ProjectRepo.ts"
import { Projects } from "./projects/Projects.ts"
// 6.4
import { AgentToolsHandlers } from "./rpc/agentTools.ts"
import { ApprovalRulesHandlers } from "./rpc/approvalRules.ts"
// 6.11
import { AsanaHandlers } from "./rpc/asana.ts"
import { ConfigArchiveHandlers } from "./rpc/configArchives.ts"
import { FanoutHandlers } from "./rpc/fanout.ts"
import { GithubRepoHandlers } from "./rpc/githubRepos.ts"
import { AttachmentHandlers } from "./rpc/attachments.ts"
import { AuthLive } from "./rpc/AuthLive.ts"
import { BoardHandlers } from "./rpc/board.ts"
import { HubHostHandlers } from "./rpc/hub.ts"
import { LinkHandlers } from "./rpc/link.ts"
import { SettingsSyncHandlers } from "./rpc/settingsSync.ts"
import { AdminHandlers } from "./rpc/admin.ts"
import { Releases } from "./update/Releases.ts"
import { Restarts } from "./update/Restarts.ts"
import { Service } from "./update/Service.ts"
import { Supervisor } from "./update/Supervisor.ts"
import { Systemd } from "./update/Systemd.ts"
import { HostUpdates } from "./update/HostUpdates.ts"
import { Updater } from "./update/Updater.ts"
import { ToolHandlers } from "./rpc/tools.ts"
import { CheckpointHandlers } from "./rpc/checkpoints.ts"
// 6.10: computer use.
import { DesktopHandlers } from "./rpc/desktop.ts"
import { SpacesHandlers } from "./rpc/spaces.ts"
import { BrowserHandlers } from "./rpc/browser.ts"
import { SpeechHandlers } from "./rpc/speech.ts"
import { LearningHandlers } from "./rpc/learning.ts"
import { GuideHandlers } from "./rpc/learningGuide.ts"
// HE-148
import { ImageHandlers } from "./rpc/images.ts"
import { ImageModel } from "./images/ImageModel.ts"
import { ImageRepo } from "./images/ImageRepo.ts"
import { Images } from "./images/Images.ts"
import { ImageTools } from "./images/ImageTools.ts"
import { Guide } from "./learning/Guide.ts"
import { GuideFiles } from "./learning/GuideFiles.ts"
import { GuideRepo } from "./learning/GuideRepo.ts"
import { LanguageServers } from "./lsp/LanguageServers.ts"
import { LspRoute } from "./http/lsp.ts"
import { Learning } from "./learning/Learning.ts"
import { LearningRepo } from "./learning/LearningRepo.ts"
import { Quiz } from "./learning/Quiz.ts"
import { TeleportHandlers } from "./rpc/teleport.ts"
import { GitHandlers } from "./rpc/git.ts"
import { HostHandlers } from "./rpc/host.ts"
import { PenHandlers } from "./rpc/pens.ts"
import { TaskDocumentHandlers } from "./rpc/taskDocuments.ts"
import { PermissionHandlers } from "./rpc/permissions.ts"
import { ConfigHandlers, ProfileHandlers } from "./rpc/profiles.ts"
import { ProjectHandlers } from "./rpc/projects.ts"
import { DeviceHandlers } from "./rpc/devices.ts"
import { PublicHandlers } from "./rpc/public.ts"
import { PushHandlers } from "./rpc/push.ts"
import { Push } from "./push/Push.ts"
import { PushRepo } from "./push/PushRepo.ts"
import { WebPush } from "./push/WebPush.ts"
import { TaskHandlers } from "./rpc/tasks.ts"
import { ThreadHandlers } from "./rpc/threads.ts"
import { About } from "./settings/About.ts"
import { Folders } from "./settings/Folders.ts"
import { HostSettings } from "./settings/HostSettings.ts"
import { SettingsRepo } from "./settings/SettingsRepo.ts"
import { Attachments } from "./tasks/Attachments.ts"
import { Dependencies } from "./tasks/Dependencies.ts"
import { Leftovers } from "./tasks/Leftovers.ts"
import { MergeFacts } from "./tasks/MergeFacts.ts"
import { RepoBranches } from "./tasks/RepoBranches.ts"
import { PenRepo } from "./tasks/PenRepo.ts"
import { Pens } from "./tasks/Pens.ts"
import { StackThreads } from "./tasks/StackThreads.ts"
import { TaskRefs } from "./tasks/TaskRefs.ts"
import { TaskTmp } from "./tasks/TaskTmp.ts"
import { TaskRepo } from "./tasks/TaskRepo.ts"
import { Tasks } from "./tasks/Tasks.ts"
import { ThreadReaders } from "./threads/ThreadReaders.ts"
import { Threads } from "./threads/Threads.ts"
import { ThreadStore } from "./threads/ThreadStore.ts"
// 6.9: the agents' own OpenTelemetry, telemetry and the event loop, analytics and disk usage.
import { OtlpRoute } from "./http/otlp.ts"
import { Lag } from "./platform/Lag.ts"
import { Telemetry } from "./platform/Telemetry.ts"
import { Analytics } from "./analytics/Analytics.ts"
import { AnalyticsRepo } from "./analytics/AnalyticsRepo.ts"
import { Disk } from "./analytics/Disk.ts"
import { AnalyticsHandlers } from "./rpc/analytics.ts"
import { TelemetryHandlers } from "./rpc/telemetry.ts"
// 6.1: terminals.
import { TerminalRoute } from "./http/terminal.ts"
import { BrowserRoute } from "./http/browser.ts"
import { SpacesRoute } from "./http/spaces.ts"
import { TerminalHandlers } from "./rpc/terminal.ts"
import { Pty } from "./terminal/Pty.ts"
import { Terminals } from "./terminal/Terminals.ts"
// 6.6
import { WorkflowFacts } from "./agents/WorkflowFacts.ts"
import { WorkflowHandlers } from "./rpc/workflows.ts"
import { WorkflowEngine } from "./workflows/WorkflowEngine.ts"
import { Workflows } from "./workflows/Workflows.ts"
import { WorkflowApprovals } from "./workflows/WorkflowApprovals.ts"
import { WorkflowStore } from "./workflows/WorkflowStore.ts"
// HE-34: plugins.
import notes from "@huntaway/plugin/example/notes"
import { GuideRpcs, ImageRpcs, LearningRpcs, PluginRpcs, SpeechRpcs } from "@huntaway/contracts"
import { PluginRoutes } from "./http/plugins.ts"
import { installed } from "./plugins/installed.ts"
import { InstalledPlugins } from "./plugins/InstalledPlugins.ts"
import { Plugins } from "./plugins/Plugins.ts"
import { PluginHandlers } from "./rpc/plugins.ts"

// The composition root (docs/plan/06-server.md, Startup): every layer, in startup order. Nothing else wires layers,
// so a test can replace any of them. An area adds its layer to its line below, in the dependency order of
// docs/plan/06-server.md; a transport adds its handlers and its group.

/**
 * Steps 1 and 2: the data folder, identity, the database brought up to date, and the HTTP client (`profiles/Usage`
 * reads Anthropic's usage endpoint). `db` is swapped for tests.
 */
export const platformLayer = <E, R>(db: Layer.Layer<Db | SqlClient.SqlClient, E, R>) =>
  // 6.9: the logs tee over telemetry, over the event loop's measurements.
  Telemetry.logs.pipe(Layer.provideMerge(Telemetry.layer), Layer.provideMerge(Lag.layer), Layer.provideMerge(PlatformBase(db)))

const PlatformBase = <E, R>(db: Layer.Layer<Db | SqlClient.SqlClient, E, R>) =>
  Layer.mergeAll(Events.layer, Changes.layer, KeyedLock.layer, Proc.layer, Migrations.layer, FetchHttpClient.layer, Listening.layer, Secrets.layer).pipe(
    Layer.provideMerge(Backup.layer),
    Layer.provideMerge(db),
    Layer.provideMerge(Identity.layer),
    // Before the identity and the database: hand over to a newer release this host updated to (8.2).
    Layer.provideMerge(Releases.execInstalled.pipe(Layer.provideMerge(Supervisor.layer))),
    Layer.provideMerge(DataDir.layer),
    Layer.provideMerge(Mac.layerWebCrypto),
    // 6.8: Web Push's cryptography; 6.10, 6.5 and 6.3: SHA-256 (a Cua Driver download, a signed webhook delivery, a
    // document's image); HE-49: AES-128-CBC and PBKDF2 to decrypt a host browser's cookies for teleport.
    Layer.provideMerge(
      Layer.mergeAll(
        KeyAgreement.layerWebCrypto,
        Kdf.layerWebCrypto,
        Aead.layerWebCrypto,
        Cipher.layerWebCrypto,
        Signature.layerWebCrypto,
        Digest.layerWebCrypto,
      ),
    ),
    Layer.provideMerge(SecureRandom.layerWebCrypto),
  )

export const PlatformLive = platformLayer(Db.layer)

// Step 4: every area, bottom up. Each line provides the ones above it.
const SettingsLive = Layer.mergeAll(About.layer, HostSettings.layer, Folders.layer).pipe(Layer.provideMerge(SettingsRepo.layer))
const ProfilesLive = Layer.mergeAll(Profiles.ensureFromConfig, Profiles.folders).pipe(
  Layer.provideMerge(Layer.mergeAll(Profiles.layer, Usage.layer, ConfigArchives.layer)),
  Layer.provideMerge(AgentConfigs.layer),
  // 6.11: Asana (connecting a profile, its search) and config archives.
  // HE-162: `ThreadRepick`, which `runs/ThreadRepicks.ts` registers with.
  Layer.provideMerge(Layer.mergeAll(ProfileRepo.layer, AgentConfigRepo.layer, Asana.layer, ThreadRepick.layer)),
  Layer.provideMerge(SettingsLive),
)
const ProjectsLive = Projects.layer.pipe(Layer.provideMerge(ProjectRepo.layer), Layer.provideMerge(ProfilesLive))
const TasksLive = Layer.mergeAll(Pens.layer, StackThreads.layer, Attachments.pruner, TaskTmp.sweeper).pipe(
  Layer.provideMerge(Layer.mergeAll(Tasks.layer, TaskRefs.layer, Attachments.layer, TaskTmp.layer)),
  Layer.provideMerge(Layer.mergeAll(TaskRepo.layer, PenRepo.layer, Leftovers.layer, Dependencies.layer, MergeFacts.layer, RepoBranches.layer)),
  Layer.provideMerge(ProjectsLive),
)
const ThreadsLive = Threads.pruner.pipe(
  Layer.provideMerge(Layer.mergeAll(Threads.layer, ThreadReaders.layer)),
  Layer.provideMerge(ThreadStore.layer),
  Layer.provideMerge(TasksLive),
)
/**
 * The git area: running git; a task's base and worktrees, status scripts (4.1), checkpoints (4.3), the Changes tab
 * (4.2). What it needs of GitHub is `GitHubAccess`, whose live layer is the github area's (4.4), built here under the
 * git area's services since it only needs `Gh`, which only needs `Git`.
 */
const GitLive = Restack.layer.pipe(
  // 4.8: restacking stack levels, over their worktrees.
  // HE-117: a set's branch name, kept clear of every repository's branches (`RepoBranches`).
  Layer.provideMerge(Layer.mergeAll(Worktrees.layer, StatusScripts.layer, ChangesTab.layer, FilesTab.layer, branchReader)),
  // 6.11: a project's folder moved or followed, which a worktree setup holds where it is.
  Layer.provideMerge(Relocation.layer.pipe(Layer.provideMerge(RelocationRepo.layer))),
  Layer.provideMerge(Layer.mergeAll(TaskBase.layer, Checkpoints.layer)),
  Layer.provideMerge(Layer.mergeAll(GitHubAccessStacked, CheckpointRepo.layer)),
  // 4.8: GitHub's stacks, which `GitHubAccess` offers the restack (it needs only `Gh` and the task rows).
  Layer.provideMerge(GhStacks.layer),
  Layer.provideMerge(Gh.layer),
  Layer.provideMerge(Git.layer),
  Layer.provideMerge(ThreadsLive),
)
/**
 * The github area: gh as one account (`Gh`, on the git line), where a task's pull request goes (`GithubRemote`), reading
 * pull requests and what agents were told of them (`PrWatch`), and a task's pull request (`PullRequests`, 4.5).
 */
const GithubLive = Layer.mergeAll(GithubRemote.layer, PrWatch.layer, PullRequests.layer, GithubRepos.layer).pipe(
  Layer.provideMerge(PrWatchRepo.layer),
  Layer.provideMerge(GitLive),
)
/**
 * What asks a model besides runs: titles, window restarts, and Codex's one-off questions (its models, skills, rate limits
 * and titles). Tests give scripted ones, so no test calls a model or starts a Codex.
 */
export interface ModelCalls<T, E1, R1, E2, R2, C = never, E3 = never, R3 = never, A = never, E4 = never, R4 = never> {
  /** `TitleModel`, and what a test drives it with (`TitleScript`). */
  readonly titles: Layer.Layer<TitleModel | T, E1, R1>
  readonly window: Layer.Layer<WindowPrompt, E2, R2>
  /** `CodexQueries`: a config's models, skills, rate limits and titles from a short-lived `codex app-server` (5.3). */
  readonly codex: Layer.Layer<CodexQueries | C, E3, R3>
  /** HE-69: `AcpQueries`: an ACP config's models, from `acp-run --list-models`, and Antigravity's limits (HE-150). */
  readonly acp: Layer.Layer<AcpQueries | A, E4, R4>
}
/** The agents area over what is above it. */
const agentsLayer = <T, E1, R1, E2, R2, C, E3, R3, A, E4, R4>(models: ModelCalls<T, E1, R1, E2, R2, C, E3, R3, A, E4, R4>) =>
  Layer.mergeAll(UsageWindow.loop, AgentTools.catchingUp).pipe(
    Layer.provideMerge(
      Layer.mergeAll(
        ApprovalRules.layer,
        Prompts.layer,
        Tokens.layer,
        ContextMeter.layer,
        Titles.layer,
        UsageWindow.layer,
        CodexQueries.registered,
        AcpQueries.registered,
      ),
    ),
    // 4.8: stack titles, over the same model as task titles.
    Layer.provideMerge(StackTitles.layer),
    // 6.4: skills and MCP servers (Prompts reads a project's gh switch), over Codex's skills.
    Layer.provideMerge(AgentTools.layer),
    Layer.provideMerge(AgentToolsRepo.layer),
    // HE-129: the skills the board ships.
    Layer.provideMerge(BuiltinSkills.layer),
    Layer.provideMerge(
      Layer.mergeAll(ApprovalRulesRepo.layer, TokenRepo.layer, ContextStatsRepo.layer, SideCalls.layer, StackTitleRepo.layer, models.titles, models.window),
    ),
    // 6.6: what the prompts, a run's end and the merge queue read of a task's workflows (the workflows area registers it).
    Layer.provideMerge(WorkflowFacts.layer),
    // A Codex config's titles are asked of Codex, as its models are (5.3); an ACP config's models of its agent (HE-69).
    Layer.provideMerge(Layer.merge(models.codex, models.acp)),
    Layer.provideMerge(GithubLive),
  )
/** The runs area over what is above it, with `output` handling runs' lines (tests give their own). */
export const runsLayer = <E, R>(output: Layer.Layer<RunOutput, E, R>) =>
  RunFollower.layer.pipe(Layer.provideMerge(output), Layer.provideMerge(Shim.layer), Layer.provideMerge(Layer.mergeAll(RunRepo.layer, RunDir.layer)))
/**
 * The runs area: the commands (`Runs`) and what a launch is made of, the follower with the Claude line handler, what
 * the server writes to a run's input, and the registry the areas below answer agents' requests through.
 */
const RunsArea = Layer.merge(Runs.layer, ThreadRepicks /* HE-162 */).pipe(
  Layer.provideMerge(LaunchFacts.layer),
  Layer.provideMerge(RunFollower.layer),
  // The line handler: Codex runs' lines to the Codex handler (5.2), the others to Claude's.
  Layer.provideMerge(CodexOutput.pipe(Layer.provide(ClaudeOutput))),
  Layer.provideMerge(Layer.mergeAll(RunInput.layer, AgentRequests.layer, RunWaits.layer, TurnHooks.layer, AssistantLaunch.layer /* 6.7 */)),
  Layer.provideMerge(BackgroundWork.layer),
  Layer.provideMerge(Shim.layer),
  Layer.provideMerge(Layer.mergeAll(RunRepo.layer, RunDir.layer)),
)
/**
 * The board's MCP servers over what is above them, with `hooks` (tests give their own): the calls, the server on Claude
 * runs' files and Codex runs' dynamic tools (5.2), and each area's tools (an area's `McpServers.register` layer joins the first line). Fresh, so that a
 * test's own, built over the whole board's services, is not the one those already have.
 */
export const mcpLayer = <E, R>(hooks: Layer.Layer<McpHooks, E, R>) =>
  Layer.mergeAll(McpControlRegistered, McpCodexRegistered).pipe(
    Layer.provideMerge(Layer.mergeAll(Layer.fresh(McpControlLive), BoardTools, GhTools, SettingsTools)),
    Layer.provideMerge(Layer.fresh(ToolCalls.layer)),
    Layer.provideMerge(Layer.mergeAll(Layer.fresh(McpServers.layer), McpCallRepo.layer, hooks)),
  )

/**
 * Node's UDP sockets and network interfaces, for mDNS: Effect's `DatagramSocket` can't pick the interface each datagram
 * goes out of, nor list them (`hosts/discovery/Udp.ts`). Named here, as Node's HTTP server is.
 */
const UdpLive = Udp.layerNode({ createSocket, networkInterfaces })

/** HE-91: the board's paired devices, which `Auth` and the relay ask about a device's token. */
const DevicesLive = Devices.layer.pipe(Layer.provideMerge(DeviceRepo.layer))

/**
 * The hosts area's connections (docs/plan/08-hosts.md), built before the board's MCP area, which asks them for the other
 * hosts a board tool call can go to (`OtherHosts`, 7.4): the links' connections, the hubs this host dialled in to, and
 * the hubs that take its agents' calls up.
 */
const HostLinksLive = Uplink.otherHosts.pipe(
  Layer.provideMerge(Layer.mergeAll(Uplink.layer, Hubs.layer)),
  Layer.provideMerge(LinkConnections.layer),
  Layer.provideMerge(Layer.mergeAll(LinkRepo.layer, SessionSeal.layer, Ssh.layer, DevicesLive)),
)

/** The rest of the hosts area, over the board's MCP area: the directory, the relay, tools called from other hosts, settings sync, discovery. */
const HostsLive = Layer.mergeAll(
  Links.layer,
  AssistantHost.layer,
  Relay.layer,
  HostTools.served,
  SettingsSyncExchange.layer,
  SettingsSync.observer,
  Discovery.layer,
  CopyConfig.layer,
).pipe(
  Layer.provideMerge(Layer.mergeAll(HostTools.layer, SettingsSync.layer, Mesh.layer)),
  Layer.provideMerge(Layer.mergeAll(SettingsSyncRepo.layer, UdpLive, Tailscale.layer)),
)

/**
 * The permissions area: prompts (with their sweeper, and Claude's `can_use_tool` requests registered), questions, and the
 * board's changes that always ask (with a deleted project's approvals expiring).
 */
const PermissionsLive = UserMessages.layer.pipe(
  Layer.provideMerge(Layer.mergeAll(Permissions.sweeper, Permissions.registered, Questions.layer, Approvals.layer, Approvals.projectsDeleted)),
  Layer.provideMerge(Permissions.layer),
  Layer.provideMerge(PermissionRepo.layer),
)

/**
 * 6.5: a project's automations and a profile's routines, taking webhook deliveries, and the scheduler (whose loop is
 * `AutomationLoops`). What routines need of the assistant is `RoutineHost`, which the assistant area (6.7) registers with.
 */
const AutomationsLive = Layer.mergeAll(Scheduler.layer, Webhooks.layer, AutomationApprovals.layer).pipe(
  Layer.provideMerge(Automations.layer),
  Layer.provideMerge(Routines.layer),
  Layer.provideMerge(Layer.mergeAll(AutomationRepo.layer, RoutineHost.layer)),
)

/** The review area (4.6): reviews, summaries of the changes, and what reviewers reported. */
const ReviewLive = Reviews.layer.pipe(
  // 6.11: comparing and picking among tasks made from one prompt.
  Layer.provideMerge(Fanout.layer),
  Layer.provideMerge(Layer.mergeAll(Summaries.layer, ReviewStats.layer)),
  Layer.provideMerge(Layer.mergeAll(ReviewRepo.layer, FanoutRepo.layer)),
)

/**
 * What a board call needs of the areas built after `ToolCalls`' (`McpHooks`): `Wait`'s `callMade` (any call but `wait`
 * ends the run's wait), `Permissions`' `askRule` (an approval rule's ask is the user's), and both `cancelled` (a call
 * the agent gave up on has its wait end and its prompt expire). Tests that need neither build `mcpLayer(Wait.hooks)`.
 */
export const BoardHooks = Layer.effect(
  McpHooks,
  Effect.gen(function* () {
    const waits = yield* Wait
    const permissions = yield* Permissions
    const expire = cancelledWith(permissions)
    return McpHooks.of({
      callMade: waits.callMade,
      askRule: askRuleWith(permissions),
      cancelled: (run, call) => Effect.andThen(waits.cancelled(run, call), expire(run, call)),
    })
  }),
)

/**
 * 6.10: computer use: the host's one Cua Driver, who drives the desktop, the journal, installing the driver, and the
 * `desktop` MCP server's tools, which it registers with the MCP area below it (desktop sits below mcp in the
 * dependency order, so mcp/ doesn't import it).
 */
const DesktopLive = DesktopTools.pipe(
  Layer.provideMerge(Desktop.layer),
  Layer.provideMerge(CuaInstall.layer),
  Layer.provideMerge(Layer.mergeAll(CuaDriver.layer, DesktopClaims.layer, DesktopOpRepo.layer)),
)

/**
 * The areas of M2 to M5 over the agents area: runs and their ends, permissions, reviews, the merge queue and pull
 * requests. `areasLayer` puts M6's on top (a `pipe` takes twenty steps at most).
 */
const runAreasLayer = <T, E1, R1, E2, R2, C, E3, R3, A, E4, R4>(models: ModelCalls<T, E1, R1, E2, R2, C, E3, R3, A, E4, R4>) =>
  // Pull requests' news for agents in review, Fix broken checks, and pull requests merged or closed on GitHub (4.5).
  Layer.mergeAll(InReview.layer, MergedWatcher.layer).pipe(
    // The merge queue and its gate (4.7): the gh tools ask the gate before a merge; the gate decides approval cards, and
    // the merge area reads `Tasks.update`'s git and GitHub facts (both registered below the areas they serve).
    Layer.provideMerge(Layer.mergeAll(Merges.registered, MergeGate.registered)),
    // 4.8: where held tasks go now, a whole stack's merge, and the agent asked to restack.
    Layer.provideMerge(Layer.mergeAll(Merges.layer, MergeTargets.layer)),
    Layer.provideMerge(MergeGate.layer),
    // 6.5: automations and routines, over the runs, tasks and approvals they use.
    Layer.provideMerge(AutomationsLive),
    // Reviews and summaries (4.6), over the runs they start.
    Layer.provideMerge(ReviewLive),
    Layer.provideMerge(PermissionsLive),
    // The end of a run, which the reactor calls: over the runs area and what a run's end tells (tokens, dev servers).
    Layer.provideMerge(RunEnds.layer),
    // DevServers reads tasks, which the runs area's own tests (`TestRuns`) don't build: it goes on top of the area.
    Layer.provideMerge(DevServers.layer),
    // HE-81: the tasks' dev servers shared with tailcat.
    Layer.provideMerge(PortForwards.layer),
    // What deleting a task and a project's setup thread are made of: runs, tasks and worktrees (4.1).
    Layer.provideMerge(Layer.mergeAll(TaskDeletion.layer, SetupThread.layer)),
    Layer.provideMerge(RunsArea),
    Layer.provideMerge(agentsLayer(models)),
  )

/**
 * The update area: the restart job, rebuilds and a hub's push (`Updater`), release updates, the systemd service. The
 * launcher (`Supervisor`) is the platform's, for the hand-over at startup. Outside the process: `Systemd`, git through
 * `Proc`, GitHub through the HTTP client.
 */
const UpdateLive = Updater.layer.pipe(
  Layer.provideMerge(Layer.mergeAll(Releases.layer, Service.layer)),
  Layer.provideMerge(Layer.mergeAll(Restarts.layer, Systemd.layer)),
)

/** 6.8: push, watching the board's events for what devices want. */
const PushLive = Push.watcher.pipe(Layer.provideMerge(Push.layer), Layer.provideMerge(Layer.mergeAll(PushRepo.layer, WebPush.layer)))

/**
 * 6.7: the profile's assistant: its memory (the workspace and its history), the brief, Google and tracked work, and what
 * it registers with the areas above it (routines, launches, turns' ends).
 */
const AssistantLive = AssistantHooks.pipe(
  Layer.provideMerge(Connections.layer),
  Layer.provideMerge(Layer.mergeAll(Brief.layer, Google.layer, Tracked.layer, Suggestions.layer)),
  Layer.provideMerge(Assistant.layer),
  Layer.provideMerge(Memory.layer),
)

/** HE-148: images generated with the Antigravity account, the projects' galleries, and the `images` MCP server's tools, over the MCP area. */
const ImagesLive = ImageTools.pipe(Layer.provideMerge(Images.layer), Layer.provideMerge(Layer.mergeAll(ImageModel.layer, ImageRepo.layer)))

/** 6.6: workflows: changing them, and the engine (registered with the agents area's `WorkflowFacts`) over its store. */
const WorkflowsLive = WorkflowApprovals.layer.pipe(
  Layer.provideMerge(Layer.mergeAll(Workflows.layer, WorkflowEngine.registered)),
  Layer.provideMerge(WorkflowEngine.layer),
  Layer.provideMerge(WorkflowStore.layer),
)

/**
 * HE-34: the plugins the server runs: those it's built with (`plugins/installed.ts`), and on a demo board the example
 * `notes` plugin too (`@huntaway/plugin/example/notes`), to show what a plugin adds.
 */
export const InstalledLive = Layer.effect(
  InstalledPlugins,
  Effect.gen(function* () {
    const config = yield* ServerConfig
    return InstalledPlugins.of({ plugins: config.demo ? [...installed, notes] : installed })
  }),
)

/** Every area's services, with `models` for the board's own model calls and `plugins` for the plugins it runs. */
export const areasLayer = <T, E1, R1, E2, R2, C, E3, R3, A, E4, R4>(
  models: ModelCalls<T, E1, R1, E2, R2, C, E3, R3, A, E4, R4>,
  plugins: Layer.Layer<InstalledPlugins, never, ServerConfig> = InstalledLive,
) =>
  // The demo board is seeded once every area is built, before Recovery runs.
  Layer.mergeAll(Reactor.layer, RecoveryLive, Board.layer).pipe(
    Layer.provideMerge(DemoLive),
    // 6.9: a profile's analytics and disk usage.
    Layer.provideMerge(Layer.mergeAll(Analytics.layer, Disk.layer).pipe(Layer.provideMerge(AnalyticsRepo.layer))),
    // A hub's Update of a linked host: over the hosts' connections and the updater.
    Layer.provideMerge(HostUpdates.layer),
    // Hosts: links, the relay, tools across hosts (M7).
    Layer.provideMerge(HostsLive),
    // Restarts, updates, releases and the service (8.1, 8.2): Recovery settles a release that has come up.
    Layer.provideMerge(UpdateLive),
    // 6.1: terminals (a tmux session per task and per terminal tool), ended with a worktree's teardown.
    Layer.provideMerge(Terminals.registered.pipe(Layer.provideMerge(Terminals.layer), Layer.provideMerge(Pty.layer))),
    // 6.10: computer use, over the MCP area it registers its server with.
    Layer.provideMerge(DesktopLive),
    // HE-35: Spaces, Linux desktops in Docker; HE-37: and the `spaces` MCP server's tools, over the MCP area.
    // HE-48: and the profiles' sign-ins, typed into a Space's browser; HE-49: teleport, which reads the host's browser and
    // uploads its sign-ins to a Space.
    Layer.provideMerge(
      SpacesTools.pipe(
        Layer.provideMerge(SignIns.layer),
        Layer.provideMerge(Teleport.layer),
        Layer.provideMerge(SignInRepo.layer),
        Layer.provideMerge(Spaces.layer),
        Layer.provideMerge(TeleportRepo.layer),
        Layer.provideMerge(Docker.layer),
      ),
    ),
    // HE-62: each task's web browser, and the `browser` MCP server's tools, over the MCP area; HE-78: and the board's
    // html_render and html_preview, whose previews use its Chrome.
    // HE-148: and generated images, beside it (a `pipe` takes twenty steps at most).
    Layer.provideMerge(
      Layer.mergeAll(Layer.mergeAll(BrowserTools, HtmlTools).pipe(Layer.provideMerge(Browsers.layer), Layer.provideMerge(ChromeInstall.layer)), ImagesLive),
    ),
    // HE-89: dictation, transcribed on this host by a speech engine in a process of its own.
    Layer.provideMerge(Speech.layer.pipe(Layer.provideMerge(SpeechEngine.layer))),
    // 6.8: push, watching the board's events for what devices want.
    Layer.provideMerge(PushLive),
    // HE-34: the plugins, over the MCP area they define their servers with.
    Layer.provideMerge(Plugins.layer.pipe(Layer.provide(plugins))),
    // The board's hooks: `Wait`'s and `Permissions`' (3.3) in one.
    Layer.provideMerge(mcpLayer(BoardHooks)),
    // The links' connections, which the board's calls go to other hosts through.
    Layer.provideMerge(HostLinksLive),
    // The waits, and the approval of a wait's command (a `Bash` prompt, `Permissions`').
    Layer.provideMerge(Layer.mergeAll(Wait.layer, CommandApproval.layerPermissions)),
    // HE-127: learning subjects and their threads, over the runs and tasks areas; HE-128: what the board's learning
    // tools do, which answers the quiz cards (`Questions.onQuizAnswer`).
    // HE-137: a subject's guide on the board, the files its editors show, and their language servers.
    Layer.provideMerge(
      Layer.mergeAll(Learning.layer, Quiz.layer, Guide.layer).pipe(
        Layer.provideMerge(GuideFiles.layer),
        Layer.provideMerge(Layer.mergeAll(LearningRepo.layer, GuideRepo.layer, LanguageServers.layer)),
      ),
    ),
    // 6.6: workflows: changing them, and the engine (registered with the agents area's `WorkflowFacts`) over its store.
    Layer.provideMerge(WorkflowsLive),
    // 6.7: the assistant, over documents (its brief) and automations (its routines).
    Layer.provideMerge(AssistantLive),
    // 6.2: a task's documents, which older tasks have (HE-122: published with the docs server now).
    Layer.provideMerge(TaskDocuments.registered.pipe(Layer.provideMerge(TaskDocuments.layer), Layer.provideMerge(TaskDocumentRepo.layer))),
    // M2 to M5's areas.
    Layer.provideMerge(runAreasLayer(models)),
  )

/** Every area's services. */
/**
 * The runs area's loops: tasks whose usage limit reset carry on (every 30 s), idle sessions are compacted (every
 * minute), the task's dev servers are looked for in `/proc` (every 4 s); and, once, no server is shown shared with tailcat
 * (`PortForwards.reset`: the shares ended with the last board). Not in `areasLayer`, so a test board's clock
 * moves without them (a day on the test clock was 20,000 scans of the machine's `/proc`); tests run a pass themselves.
 */
export const RunLoops = Layer.mergeAll(Runs.limitResets, Compaction, DevServers.scanner, PortForwards.reset)

/**
 * The pull requests' loops (4.5): the in-review watcher (every 15 s) and the merged watcher (30 s after start, then every
 * 3 minutes). Not in `areasLayer`, as `RunLoops`: tests run `InReview.sweep` and `MergedWatcher.check` themselves.
 */
export const PrLoops = Layer.mergeAll(InReview.watcher, MergedWatcher.loop)

/** 6.5: the automations' scheduler (a pass every 5 s, pruning every hour). Not in `areasLayer`: tests run `Scheduler.tick`. */
export const AutomationLoops = Scheduler.loop

/** HE-28: the board's look at the connections the assistant's open cards ask for. Not in tests: they run `Connections.sweep`. */
export const AssistantLoops = Connections.watcher

/** 6.9: the telemetry exporter (with the minute's metrics) and the event loop's ticker. Not in tests, as `RunLoops`. */
export const PlatformLoops = Layer.mergeAll(Telemetry.exporter, Lag.ticker)

/** Every area's services, and their loops. */
/** 6.11: the fingerprint recorder (what each project's folder is, until its history is known: now, then hourly); 9.2: the git facts' sweep. */
export const ProjectLoops = Layer.mergeAll(Projects.recorder, Projects.gitSweeper)

export const AreasLive = Layer.mergeAll(RunLoops, PrLoops, ProjectLoops, AutomationLoops, AssistantLoops, PlatformLoops, Terminals.reaper /* 6.1 */).pipe(
  Layer.provideMerge(areasLayer({ titles: TitleModel.layer, window: WindowPrompt.layer, codex: CodexQueriesLive, acp: AcpQueriesLive })),
)

/** The groups served (`HostRpcs` once every area has its handlers). One line per area. */
export const Served = PublicRpcs.merge(
  HostRpcGroup,
  HubHostRpcs,
  DeviceRpcs,
  LinkRpcs,
  SettingsSyncRpcs,
  AdminRpcs,
  ToolRpcs,
  ProfileRpcs,
  ConfigRpcs,
  ProjectRpcs,
  TaskRpcs,
  BoardRpcs,
  PenRpcs,
  AttachmentRpcs,
  ApprovalRulesRpcs,
  ThreadRpcs,
  PermissionRpcs,
  CheckpointRpcs,
  GitRpcs,
  // 6.3
  // 6.1
  TerminalRpcs,
  // HE-62
  BrowserRpcs,
  // 6.11
  AsanaRpcs,
  ConfigArchiveRpcs,
  FanoutRpcs,
  GithubRepoRpcs,
  // 6.10: computer use.
  DesktopRpcs,
  // HE-35
  SpacesRpcs,
  // HE-49
  TeleportRpcs,
  // 6.4
  AgentToolsRpcs,
  // 6.9
  TelemetryRpcs,
  AnalyticsRpcs,
  PushRpcs,
  TaskDocumentRpcs,
  // 6.5
  AutomationRpcs,
  // 6.7
  AssistantRpcs,
  // 6.6
  WorkflowRpcs,
  // HE-34
  PluginRpcs,
  // HE-89
  SpeechRpcs,
  // HE-127
  LearningRpcs,
  // HE-137
  GuideRpcs,
  // HE-148
  ImageRpcs,
)

/** Their handlers. One line per area. */
export const HandlersLive = Layer.mergeAll(
  PublicHandlers,
  HostHandlers,
  HubHostHandlers,
  DeviceHandlers,
  LinkHandlers,
  SettingsSyncHandlers,
  AdminHandlers,
  ToolHandlers,
  ProfileHandlers,
  ConfigHandlers,
  ProjectHandlers,
  TaskHandlers,
  BoardHandlers,
  PenHandlers,
  AttachmentHandlers,
  ApprovalRulesHandlers,
  ThreadHandlers,
  PermissionHandlers,
  CheckpointHandlers,
  GitHandlers,
  // 6.3
  // 6.1
  TerminalHandlers,
  // HE-62
  BrowserHandlers,
  // 6.11
  AsanaHandlers,
  ConfigArchiveHandlers,
  FanoutHandlers,
  GithubRepoHandlers,
  // 6.10: computer use.
  DesktopHandlers,
  // HE-35
  SpacesHandlers,
  TeleportHandlers,
  // 6.4
  AgentToolsHandlers,
  // 6.9
  TelemetryHandlers,
  AnalyticsHandlers,
  PushHandlers,
  TaskDocumentHandlers,
  // 6.5
  AutomationHandlers,
  // 6.7
  AssistantHandlers,
  // 6.6
  WorkflowHandlers,
  // HE-34
  PluginHandlers,
  // HE-89
  SpeechHandlers,
  // HE-127
  LearningHandlers,
  GuideHandlers,
  ImageHandlers,
).pipe(Layer.provideMerge(AuthLive))

/** The RPC groups over a websocket and over HTTP POST, on `/api/rpc`. */
export const RpcLive = Layer.mergeAll(
  RpcServer.layerHttp({ group: Served, path: "/api/rpc", protocol: "websocket" }),
  RpcServer.layerHttp({ group: Served, path: "/api/rpc", protocol: "http" }),
).pipe(Layer.provide(HandlersLive), Layer.provide(RpcNdjsonServer))

/** The routes the server answers, `/api` first, then the UI. */
export const RoutesLive = Layer.mergeAll(
  RpcLive,
  HealthRoute,
  RelayRoute,
  LinkStreamRoute,
  McpHttpRoute,
  OtlpRoute /* 6.9 */,
  TerminalRoute /* 6.1 */,
  LspRoute /* HE-137 */,
  BrowserRoute /* HE-62 */,
  SpacesRoute /* HE-35 */,
  // 6.5: automations' webhooks.
  WebhookRoute,
  // HE-34: the plugins' routes.
  PluginRoutes,
  ApiNotFound,
  StaticUi,
  HttpRouter.cors({ maxAge: 86400 }),
  BodyLimit,
  ResponseCompression,
)

/**
 * The whole server. The listener binds last, once every area is built and recovery has run, so no request reaches a
 * server that is still starting (the old server bound first and held requests at a gate instead).
 */
export const serverLayer = (config: ServerConfig["Service"]) =>
  // Once it listens, this host dials the hubs it is a host of and discovery answers on the port it got (step 6).
  Layer.mergeAll(HttpRouter.serve(RoutesLive, { disableListenLog: true, disableLogger: true }), Hubs.dialIn, Discovery.responder).pipe(
    Layer.provideMerge(NodeHttpServer.layer(createServer, { port: config.port, host: config.host, websocket: websocketOptions })),
    Layer.provideMerge(AreasLive),
    Layer.provideMerge(PlatformLive),
    Layer.provideMerge(NodeServices.layer),
  )
