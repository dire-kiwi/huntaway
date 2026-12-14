import * as NodeHttpServer from "@effect/platform-node/NodeHttpServer"
import * as NodeServices from "@effect/platform-node/NodeServices"
import { Effect, Layer } from "effect"
import { Aead, Cipher, Digest, Kdf, KeyAgreement, Mac, SecureRandom, Signature } from "effect/crypto"
import { FetchHttpClient, HttpRouter } from "effect/http"
import { RpcServer } from "effect/rpc"
import type { SqlClient } from "effect/sql"
import { createSocket } from "node:dgram"
import { createServer } from "node:http"
import { networkInterfaces } from "node:os"
import { HostRpcs, HubRpcs, LinkRpcs, PublicRpcs } from "@huntaway/contracts"
import notes from "@huntaway/plugin/example/notes"
import { AcpQueries } from "./agents/AcpQueries.ts"
import { AcpQueriesLive } from "./agents/acp/AcpQueriesLive.ts"
import { AgentTools } from "./agents/AgentTools.ts"
import { AgentToolsRepo } from "./agents/AgentToolsRepo.ts"
import { ApprovalRules } from "./agents/ApprovalRules.ts"
import { ApprovalRulesRepo } from "./agents/ApprovalRulesRepo.ts"
import { BuiltinSkills } from "./agents/BuiltinSkills.ts"
import { CodexQueries } from "./agents/CodexQueries.ts"
import { CodexQueriesLive } from "./agents/codex/CodexQueriesLive.ts"
import { ContextMeter } from "./agents/ContextMeter.ts"
import { ContextStatsRepo } from "./agents/ContextStatsRepo.ts"
import { Prompts } from "./agents/Prompts.ts"
import { SideCalls } from "./agents/SideCalls.ts"
import { StackTitleRepo } from "./agents/StackTitleRepo.ts"
import { StackTitles } from "./agents/StackTitles.ts"
import { TitleModel } from "./agents/TitleModel.ts"
import { Titles } from "./agents/Titles.ts"
import { TokenRepo } from "./agents/TokenRepo.ts"
import { Tokens } from "./agents/Tokens.ts"
import { UsageWindow } from "./agents/UsageWindow.ts"
import { WindowPrompt } from "./agents/WindowPrompt.ts"
import { WorkflowFacts } from "./agents/WorkflowFacts.ts"
import { Analytics } from "./analytics/Analytics.ts"
import { AnalyticsRepo } from "./analytics/AnalyticsRepo.ts"
import { Disk } from "./analytics/Disk.ts"
import { Assistant } from "./assistant/Assistant.ts"
import { AssistantHooks } from "./assistant/AssistantHooks.ts"
import { Brief } from "./assistant/Brief.ts"
import { Connections } from "./assistant/Connections.ts"
import { Google } from "./assistant/Google.ts"
import { Memory } from "./assistant/Memory.ts"
import { Suggestions } from "./assistant/Suggestions.ts"
import { Tracked } from "./assistant/Tracked.ts"
import { AutomationApprovals } from "./automations/AutomationApprovals.ts"
import { AutomationRepo } from "./automations/AutomationRepo.ts"
import { Automations } from "./automations/Automations.ts"
import { RoutineHost } from "./automations/RoutineHost.ts"
import { Routines } from "./automations/Routines.ts"
import { Scheduler } from "./automations/Scheduler.ts"
import { Webhooks } from "./automations/Webhooks.ts"
import { Board } from "./board/Board.ts"
import { Browsers } from "./browser/Browsers.ts"
import { BrowserTools } from "./browser/BrowserTools.ts"
import { ChromeInstall } from "./browser/ChromeInstall.ts"
import { HtmlTools } from "./browser/HtmlRender.ts"
import { CuaDriver } from "./desktop/CuaDriver.ts"
import { CuaInstall } from "./desktop/CuaInstall.ts"
import { Desktop } from "./desktop/Desktop.ts"
import { DesktopClaims } from "./desktop/DesktopClaims.ts"
import { DesktopOpRepo } from "./desktop/DesktopOpRepo.ts"
import { DesktopTools } from "./desktop/DesktopTools.ts"
import { TaskDocumentRepo } from "./docs/TaskDocumentRepo.ts"
import { TaskDocuments } from "./docs/TaskDocuments.ts"
import { branchReader } from "./git/branchNames.ts"
import { ChangesTab } from "./git/ChangesTab.ts"
import { CheckpointRepo } from "./git/CheckpointRepo.ts"
import { Checkpoints } from "./git/Checkpoints.ts"
import { FilesTab } from "./git/FilesTab.ts"
import { Git } from "./git/Git.ts"
import { Relocation } from "./git/Relocation.ts"
import { RelocationRepo } from "./git/RelocationRepo.ts"
import { Restack } from "./git/Restack.ts"
import { StatusScripts } from "./git/StatusScripts.ts"
import { TaskBase } from "./git/TaskBase.ts"
import { Worktrees } from "./git/Worktrees.ts"
import { Gh } from "./github/Gh.ts"
import { GhStacks } from "./github/GhStacks.ts"
import { GitHubAccessStacked } from "./github/GitHubAccessLive.ts"
import { GithubRemote } from "./github/GithubRemote.ts"
import { GithubRepos } from "./github/GithubRepos.ts"
import { PrWatch } from "./github/PrWatch.ts"
import { PrWatchRepo } from "./github/PrWatchRepo.ts"
import { PullRequests } from "./github/PullRequests.ts"
import { AssistantHost } from "./hosts/AssistantHost.ts"
import { CopyConfig } from "./hosts/CopyConfig.ts"
import { DeviceRepo } from "./hosts/DeviceRepo.ts"
import { Devices } from "./hosts/Devices.ts"
import { Discovery } from "./hosts/Discovery.ts"
import { Tailscale } from "./hosts/discovery/Tailscale.ts"
import { Udp } from "./hosts/discovery/Udp.ts"
import { HostTools } from "./hosts/HostTools.ts"
import { Hubs } from "./hosts/Hubs.ts"
import { LinkConnections } from "./hosts/LinkConnections.ts"
import { LinkRepo } from "./hosts/LinkRepo.ts"
import { Links } from "./hosts/Links.ts"
import { Mesh } from "./hosts/Mesh.ts"
import { Relay } from "./hosts/Relay.ts"
import { SessionSeal } from "./hosts/SessionSeal.ts"
import { SettingsSync } from "./hosts/SettingsSync.ts"
import { SettingsSyncExchange } from "./hosts/SettingsSyncExchange.ts"
import { SettingsSyncRepo } from "./hosts/SettingsSyncRepo.ts"
import { Ssh } from "./hosts/Ssh.ts"
import { Uplink } from "./hosts/Uplink.ts"
import { BrowserRoute } from "./http/browser.ts"
import { OtlpRoute } from "./http/otlp.ts"
import {
  ApiNotFound,
  BodyLimit,
  HealthRoute,
  LinkStreamRoute,
  LspRoute,
  PluginRoutes,
  RelayRoute,
  ResponseCompression,
  StaticUi,
  TerminalRoute,
  WebhookRoute,
} from "./http/routes.ts"
import { SpacesRoute } from "./http/spaces.ts"
import { RpcNdjsonServer, websocketOptions } from "./http/websocket.ts"
import { ImageModel } from "./images/ImageModel.ts"
import { ImageRepo } from "./images/ImageRepo.ts"
import { Images } from "./images/Images.ts"
import { ImageTools } from "./images/ImageTools.ts"
import { Guide } from "./learning/Guide.ts"
import { GuideFiles } from "./learning/GuideFiles.ts"
import { GuideRepo } from "./learning/GuideRepo.ts"
import { Learning } from "./learning/Learning.ts"
import { LearningRepo } from "./learning/LearningRepo.ts"
import { Quiz } from "./learning/Quiz.ts"
import { DemoLive } from "./lifecycle/Demo.ts"
import { Reactor } from "./lifecycle/Reactor.ts"
import { RecoveryLive } from "./lifecycle/Recovery.ts"
import { LanguageServers } from "./lsp/LanguageServers.ts"
import { McpCallRepo } from "./mcp/McpCallRepo.ts"
import { askRuleWith, cancelledWith, McpHooks } from "./mcp/McpHooks.ts"
import { McpServers } from "./mcp/McpServers.ts"
import { ToolCalls } from "./mcp/ToolCalls.ts"
import { BoardTools } from "./mcp/tools/board.ts"
import { GhTools } from "./mcp/tools/gh.ts"
import { SettingsTools } from "./mcp/tools/settings.ts"
import { McpCodexRegistered } from "./mcp/transport/codex.ts"
import { McpControlLive, McpControlRegistered } from "./mcp/transport/control.ts"
import { McpHttpRoute } from "./mcp/transport/http.ts"
import { Wait } from "./mcp/Wait.ts"
import { CommandApproval } from "./mcp/wait/CommandApproval.ts"
import { MergedWatcher } from "./merge/MergedWatcher.ts"
import { MergeGate } from "./merge/MergeGate.ts"
import { Merges } from "./merge/Merges.ts"
import { MergeTargets } from "./merge/MergeTargets.ts"
import { Approvals } from "./permissions/Approvals.ts"
import { PermissionRepo } from "./permissions/PermissionRepo.ts"
import { Permissions } from "./permissions/Permissions.ts"
import { Questions } from "./permissions/Questions.ts"
import { UserMessages } from "./permissions/UserMessages.ts"
import { Backup } from "./platform/Backup.ts"
import { Changes } from "./platform/Changes.ts"
import { DataDir } from "./platform/DataDir.ts"
import { Db } from "./platform/Db.ts"
import { Events } from "./platform/Events.ts"
import { Identity } from "./platform/Identity.ts"
import { KeyedLock } from "./platform/KeyedLock.ts"
import { Lag } from "./platform/Lag.ts"
import { Listening } from "./platform/Listening.ts"
import { Migrations } from "./platform/Migrations.ts"
import { Proc } from "./platform/Proc.ts"
import { Secrets } from "./platform/Secrets.ts"
import { ServerConfig } from "./platform/ServerConfig.ts"
import { Telemetry } from "./platform/Telemetry.ts"
import { installed } from "./plugins/installed.ts"
import { InstalledPlugins } from "./plugins/InstalledPlugins.ts"
import { Plugins } from "./plugins/Plugins.ts"
import { AgentConfigRepo } from "./profiles/AgentConfigRepo.ts"
import { AgentConfigs } from "./profiles/AgentConfigs.ts"
import { Asana } from "./profiles/Asana.ts"
import { ConfigArchives } from "./profiles/ConfigArchives.ts"
import { ProfileRepo } from "./profiles/ProfileRepo.ts"
import { Profiles } from "./profiles/Profiles.ts"
import { ThreadRepick } from "./profiles/ThreadRepick.ts"
import { Usage } from "./profiles/Usage.ts"
import { ProjectRepo } from "./projects/ProjectRepo.ts"
import { Projects } from "./projects/Projects.ts"
import { Push } from "./push/Push.ts"
import { PushRepo } from "./push/PushRepo.ts"
import { WebPush } from "./push/WebPush.ts"
import { Fanout } from "./review/Fanout.ts"
import { FanoutRepo } from "./review/FanoutRepo.ts"
import { InReview } from "./review/InReview.ts"
import { ReviewRepo } from "./review/ReviewRepo.ts"
import { Reviews } from "./review/Reviews.ts"
import { ReviewStats } from "./review/ReviewStats.ts"
import { Summaries } from "./review/Summaries.ts"
import { AuthLive } from "./rpc/AuthLive.ts"
import { AllHostHandlers } from "./rpc/host.ts"
import { AllInteractiveHandlers } from "./rpc/interactive.ts"
import { AllLearningHandlers } from "./rpc/learning.ts"
import { AllProjectHandlers } from "./rpc/projects.ts"
import { PublicHandlers } from "./rpc/public.ts"
import { AllNetworkHandlers } from "./rpc/settingsSync.ts"
import { AllTaskHandlers } from "./rpc/tasks.ts"
import { AllThreadHandlers } from "./rpc/threads.ts"
import { AgentRequests } from "./runs/AgentRequests.ts"
import { AssistantLaunch } from "./runs/AssistantLaunch.ts"
import { BackgroundWork } from "./runs/BackgroundWork.ts"
import { ClaudeOutput } from "./runs/claude/output.ts"
import { CodexOutput } from "./runs/codex/output.ts"
import { Compaction } from "./runs/Compaction.ts"
import { DevServers } from "./runs/DevServers.ts"
import { LaunchFacts } from "./runs/LaunchFacts.ts"
import { PortForwards } from "./runs/PortForwards.ts"
import { RunDir } from "./runs/RunDir.ts"
import { RunEnds } from "./runs/RunEnds.ts"
import { RunFollower } from "./runs/RunFollower.ts"
import { RunInput } from "./runs/RunInput.ts"
import type { RunOutput } from "./runs/RunOutput.ts"
import { RunRepo } from "./runs/RunRepo.ts"
import { Runs } from "./runs/Runs.ts"
import { RunWaits } from "./runs/RunWaits.ts"
import { SetupThread } from "./runs/SetupThread.ts"
import { Shim } from "./runs/Shim.ts"
import { TaskDeletion } from "./runs/TaskDeletion.ts"
import { ThreadRepicks } from "./runs/ThreadRepicks.ts"
import { TurnHooks } from "./runs/TurnHooks.ts"
import { About } from "./settings/About.ts"
import { Folders } from "./settings/Folders.ts"
import { HostSettings } from "./settings/HostSettings.ts"
import { SettingsRepo } from "./settings/SettingsRepo.ts"
import { Docker } from "./spaces/Docker.ts"
import { SignInRepo } from "./spaces/SignInRepo.ts"
import { SignIns } from "./spaces/SignIns.ts"
import { Spaces } from "./spaces/Spaces.ts"
import { SpacesTools } from "./spaces/SpacesTools.ts"
import { Teleport } from "./spaces/Teleport.ts"
import { TeleportRepo } from "./spaces/TeleportRepo.ts"
import { Speech } from "./speech/Speech.ts"
import { SpeechEngine } from "./speech/SpeechEngine.ts"
import { Attachments } from "./tasks/Attachments.ts"
import { Dependencies } from "./tasks/Dependencies.ts"
import { Leftovers } from "./tasks/Leftovers.ts"
import { MergeFacts } from "./tasks/MergeFacts.ts"
import { PenRepo } from "./tasks/PenRepo.ts"
import { Pens } from "./tasks/Pens.ts"
import { RepoBranches } from "./tasks/RepoBranches.ts"
import { StackThreads } from "./tasks/StackThreads.ts"
import { TaskRefs } from "./tasks/TaskRefs.ts"
import { TaskRepo } from "./tasks/TaskRepo.ts"
import { Tasks } from "./tasks/Tasks.ts"
import { TaskTmp } from "./tasks/TaskTmp.ts"
import { Pty } from "./terminal/Pty.ts"
import { Terminals } from "./terminal/Terminals.ts"
import { ThreadReaders } from "./threads/ThreadReaders.ts"
import { Threads } from "./threads/Threads.ts"
import { ThreadStore } from "./threads/ThreadStore.ts"
import { HostUpdates } from "./update/HostUpdates.ts"
import { Releases } from "./update/Releases.ts"
import { Restarts } from "./update/Restarts.ts"
import { Service } from "./update/Service.ts"
import { Supervisor } from "./update/Supervisor.ts"
import { Systemd } from "./update/Systemd.ts"
import { Updater } from "./update/Updater.ts"
import { WorkflowApprovals } from "./workflows/WorkflowApprovals.ts"
import { WorkflowEngine } from "./workflows/WorkflowEngine.ts"
import { Workflows } from "./workflows/Workflows.ts"
import { WorkflowStore } from "./workflows/WorkflowStore.ts"

export const platformLayer = <E, R>(db: Layer.Layer<Db | SqlClient.SqlClient, E, R>) =>
  Telemetry.logs.pipe(Layer.provideMerge(Telemetry.layer), Layer.provideMerge(Lag.layer), Layer.provideMerge(PlatformBase(db)))

const PlatformBase = <E, R>(db: Layer.Layer<Db | SqlClient.SqlClient, E, R>) =>
  Layer.mergeAll(Events.layer, Changes.layer, KeyedLock.layer, Proc.layer, Migrations.layer, FetchHttpClient.layer, Listening.layer, Secrets.layer).pipe(
    Layer.provideMerge(Backup.layer),
    Layer.provideMerge(db),
    Layer.provideMerge(Identity.layer),
    Layer.provideMerge(Releases.execInstalled.pipe(Layer.provideMerge(Supervisor.layer))),
    Layer.provideMerge(DataDir.layer),
    Layer.provideMerge(
      Layer.mergeAll(
        Mac.layerWebCrypto,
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

const SettingsLive = Layer.mergeAll(About.layer, HostSettings.layer, Folders.layer).pipe(Layer.provideMerge(SettingsRepo.layer))
const ProfilesLive = Layer.mergeAll(Profiles.ensureFromConfig, Profiles.folders).pipe(
  Layer.provideMerge(Layer.mergeAll(Profiles.layer, Usage.layer, ConfigArchives.layer)),
  Layer.provideMerge(AgentConfigs.layer),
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
const GitLive = Restack.layer.pipe(
  Layer.provideMerge(Layer.mergeAll(Worktrees.layer, StatusScripts.layer, ChangesTab.layer, FilesTab.layer, branchReader)),
  Layer.provideMerge(Relocation.layer.pipe(Layer.provideMerge(RelocationRepo.layer))),
  Layer.provideMerge(Layer.mergeAll(TaskBase.layer, Checkpoints.layer)),
  Layer.provideMerge(Layer.mergeAll(GitHubAccessStacked, CheckpointRepo.layer)),
  Layer.provideMerge(GhStacks.layer),
  Layer.provideMerge(Gh.layer),
  Layer.provideMerge(Git.layer),
  Layer.provideMerge(ThreadsLive),
)
const GithubLive = Layer.mergeAll(GithubRemote.layer, PrWatch.layer, PullRequests.layer, GithubRepos.layer).pipe(
  Layer.provideMerge(PrWatchRepo.layer),
  Layer.provideMerge(GitLive),
)

export interface ModelCalls<T, E1, R1, E2, R2, C = never, E3 = never, R3 = never, A = never, E4 = never, R4 = never> {
  readonly titles: Layer.Layer<TitleModel | T, E1, R1>
  readonly window: Layer.Layer<WindowPrompt, E2, R2>
  readonly codex: Layer.Layer<CodexQueries | C, E3, R3>
  readonly acp: Layer.Layer<AcpQueries | A, E4, R4>
}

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
    Layer.provideMerge(StackTitles.layer),
    Layer.provideMerge(AgentTools.layer),
    Layer.provideMerge(AgentToolsRepo.layer),
    Layer.provideMerge(BuiltinSkills.layer),
    Layer.provideMerge(
      Layer.mergeAll(ApprovalRulesRepo.layer, TokenRepo.layer, ContextStatsRepo.layer, SideCalls.layer, StackTitleRepo.layer, models.titles, models.window),
    ),
    Layer.provideMerge(WorkflowFacts.layer),
    Layer.provideMerge(Layer.merge(models.codex, models.acp)),
    Layer.provideMerge(GithubLive),
  )

export const runsLayer = <E, R>(output: Layer.Layer<RunOutput, E, R>) =>
  RunFollower.layer.pipe(Layer.provideMerge(output), Layer.provideMerge(Shim.layer), Layer.provideMerge(Layer.mergeAll(RunRepo.layer, RunDir.layer)))

const RunsArea = Layer.merge(Runs.layer, ThreadRepicks).pipe(
  Layer.provideMerge(LaunchFacts.layer),
  Layer.provideMerge(RunFollower.layer),
  Layer.provideMerge(CodexOutput.pipe(Layer.provide(ClaudeOutput))),
  Layer.provideMerge(Layer.mergeAll(RunInput.layer, AgentRequests.layer, RunWaits.layer, TurnHooks.layer, AssistantLaunch.layer)),
  Layer.provideMerge(BackgroundWork.layer),
  Layer.provideMerge(Shim.layer),
  Layer.provideMerge(Layer.mergeAll(RunRepo.layer, RunDir.layer)),
)

export const mcpLayer = <E, R>(hooks: Layer.Layer<McpHooks, E, R>) =>
  Layer.mergeAll(McpControlRegistered, McpCodexRegistered).pipe(
    Layer.provideMerge(Layer.mergeAll(Layer.fresh(McpControlLive), BoardTools, GhTools, SettingsTools)),
    Layer.provideMerge(Layer.fresh(ToolCalls.layer)),
    Layer.provideMerge(Layer.mergeAll(Layer.fresh(McpServers.layer), McpCallRepo.layer, hooks)),
  )

const UdpLive = Udp.layerNode({ createSocket, networkInterfaces })
const DevicesLive = Devices.layer.pipe(Layer.provideMerge(DeviceRepo.layer))
const HostLinksLive = Uplink.otherHosts.pipe(
  Layer.provideMerge(Layer.mergeAll(Uplink.layer, Hubs.layer)),
  Layer.provideMerge(LinkConnections.layer),
  Layer.provideMerge(Layer.mergeAll(LinkRepo.layer, SessionSeal.layer, Ssh.layer, DevicesLive)),
)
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
const PermissionsLive = UserMessages.layer.pipe(
  Layer.provideMerge(Layer.mergeAll(Permissions.sweeper, Permissions.registered, Questions.layer, Approvals.layer, Approvals.projectsDeleted)),
  Layer.provideMerge(Permissions.layer),
  Layer.provideMerge(PermissionRepo.layer),
)
const AutomationsLive = Layer.mergeAll(Scheduler.layer, Webhooks.layer, AutomationApprovals.layer).pipe(
  Layer.provideMerge(Automations.layer),
  Layer.provideMerge(Routines.layer),
  Layer.provideMerge(Layer.mergeAll(AutomationRepo.layer, RoutineHost.layer)),
)
const ReviewLive = Reviews.layer.pipe(
  Layer.provideMerge(Fanout.layer),
  Layer.provideMerge(Layer.mergeAll(Summaries.layer, ReviewStats.layer)),
  Layer.provideMerge(Layer.mergeAll(ReviewRepo.layer, FanoutRepo.layer)),
)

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

const DesktopLive = DesktopTools.pipe(
  Layer.provideMerge(Desktop.layer),
  Layer.provideMerge(CuaInstall.layer),
  Layer.provideMerge(Layer.mergeAll(CuaDriver.layer, DesktopClaims.layer, DesktopOpRepo.layer)),
)
const runAreasLayer = <T, E1, R1, E2, R2, C, E3, R3, A, E4, R4>(models: ModelCalls<T, E1, R1, E2, R2, C, E3, R3, A, E4, R4>) =>
  Layer.mergeAll(InReview.layer, MergedWatcher.layer).pipe(
    Layer.provideMerge(Layer.mergeAll(Merges.registered, MergeGate.registered)),
    Layer.provideMerge(Layer.mergeAll(Merges.layer, MergeTargets.layer)),
    Layer.provideMerge(MergeGate.layer),
    Layer.provideMerge(AutomationsLive),
    Layer.provideMerge(ReviewLive),
    Layer.provideMerge(PermissionsLive),
    Layer.provideMerge(RunEnds.layer),
    Layer.provideMerge(DevServers.layer),
    Layer.provideMerge(PortForwards.layer),
    Layer.provideMerge(Layer.mergeAll(TaskDeletion.layer, SetupThread.layer)),
    Layer.provideMerge(RunsArea),
    Layer.provideMerge(agentsLayer(models)),
  )
const UpdateLive = Updater.layer.pipe(
  Layer.provideMerge(Layer.mergeAll(Releases.layer, Service.layer)),
  Layer.provideMerge(Layer.mergeAll(Restarts.layer, Systemd.layer)),
)
const PushLive = Push.watcher.pipe(Layer.provideMerge(Push.layer), Layer.provideMerge(Layer.mergeAll(PushRepo.layer, WebPush.layer)))
const AssistantLive = AssistantHooks.pipe(
  Layer.provideMerge(Connections.layer),
  Layer.provideMerge(Layer.mergeAll(Brief.layer, Google.layer, Tracked.layer, Suggestions.layer)),
  Layer.provideMerge(Assistant.layer),
  Layer.provideMerge(Memory.layer),
)
const ImagesLive = ImageTools.pipe(Layer.provideMerge(Images.layer), Layer.provideMerge(Layer.mergeAll(ImageModel.layer, ImageRepo.layer)))
const WorkflowsLive = WorkflowApprovals.layer.pipe(
  Layer.provideMerge(Layer.mergeAll(Workflows.layer, WorkflowEngine.registered)),
  Layer.provideMerge(WorkflowEngine.layer),
  Layer.provideMerge(WorkflowStore.layer),
)

export const InstalledLive = Layer.effect(
  InstalledPlugins,
  Effect.map(ServerConfig, (config) => InstalledPlugins.of({ plugins: config.demo ? [...installed, notes] : installed })),
)

export const areasLayer = <T, E1, R1, E2, R2, C, E3, R3, A, E4, R4>(
  models: ModelCalls<T, E1, R1, E2, R2, C, E3, R3, A, E4, R4>,
  plugins: Layer.Layer<InstalledPlugins, never, ServerConfig> = InstalledLive,
) =>
  Layer.mergeAll(Reactor.layer, RecoveryLive, Board.layer).pipe(
    Layer.provideMerge(DemoLive),
    Layer.provideMerge(Layer.mergeAll(Analytics.layer, Disk.layer).pipe(Layer.provideMerge(AnalyticsRepo.layer))),
    Layer.provideMerge(HostUpdates.layer),
    Layer.provideMerge(HostsLive),
    Layer.provideMerge(UpdateLive),
    Layer.provideMerge(Terminals.registered.pipe(Layer.provideMerge(Terminals.layer), Layer.provideMerge(Pty.layer))),
    Layer.provideMerge(DesktopLive),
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
    Layer.provideMerge(
      Layer.mergeAll(Layer.mergeAll(BrowserTools, HtmlTools).pipe(Layer.provideMerge(Browsers.layer), Layer.provideMerge(ChromeInstall.layer)), ImagesLive),
    ),
    Layer.provideMerge(Speech.layer.pipe(Layer.provideMerge(SpeechEngine.layer))),
    Layer.provideMerge(PushLive),
    Layer.provideMerge(Plugins.layer.pipe(Layer.provide(plugins))),
    Layer.provideMerge(mcpLayer(BoardHooks)),
    Layer.provideMerge(HostLinksLive),
    Layer.provideMerge(Layer.mergeAll(Wait.layer, CommandApproval.layerPermissions)),
    Layer.provideMerge(
      Layer.mergeAll(Learning.layer, Quiz.layer, Guide.layer).pipe(
        Layer.provideMerge(GuideFiles.layer),
        Layer.provideMerge(Layer.mergeAll(LearningRepo.layer, GuideRepo.layer, LanguageServers.layer)),
      ),
    ),
    Layer.provideMerge(WorkflowsLive),
    Layer.provideMerge(AssistantLive),
    Layer.provideMerge(TaskDocuments.registered.pipe(Layer.provideMerge(TaskDocuments.layer), Layer.provideMerge(TaskDocumentRepo.layer))),
    Layer.provideMerge(runAreasLayer(models)),
  )

export const RunLoops = Layer.mergeAll(Runs.limitResets, Compaction, DevServers.scanner, PortForwards.reset)
export const PrLoops = Layer.mergeAll(InReview.watcher, MergedWatcher.loop)
export const AutomationLoops = Scheduler.loop
export const AssistantLoops = Connections.watcher
export const PlatformLoops = Layer.mergeAll(Telemetry.exporter, Lag.ticker)
export const ProjectLoops = Layer.mergeAll(Projects.recorder, Projects.gitSweeper)

export const AreasLive = Layer.mergeAll(RunLoops, PrLoops, ProjectLoops, AutomationLoops, AssistantLoops, PlatformLoops, Terminals.reaper).pipe(
  Layer.provideMerge(areasLayer({ titles: TitleModel.layer, window: WindowPrompt.layer, codex: CodexQueriesLive, acp: AcpQueriesLive })),
)

export const Served = PublicRpcs.merge(HostRpcs, HubRpcs, LinkRpcs)

export const HandlersLive = Layer.mergeAll(
  PublicHandlers,
  AllHostHandlers,
  AllProjectHandlers,
  AllTaskHandlers,
  AllThreadHandlers,
  AllLearningHandlers,
  AllNetworkHandlers,
  AllInteractiveHandlers,
).pipe(Layer.provideMerge(AuthLive))

export const RpcLive = Layer.mergeAll(
  RpcServer.layerHttp({ group: Served, path: "/api/rpc", protocol: "websocket" }),
  RpcServer.layerHttp({ group: Served, path: "/api/rpc", protocol: "http" }),
).pipe(Layer.provide(HandlersLive), Layer.provide(RpcNdjsonServer))

export const RoutesLive = Layer.mergeAll(
  RpcLive,
  HealthRoute,
  RelayRoute,
  LinkStreamRoute,
  McpHttpRoute,
  OtlpRoute,
  TerminalRoute,
  LspRoute,
  BrowserRoute,
  SpacesRoute,
  WebhookRoute,
  PluginRoutes,
  ApiNotFound,
  StaticUi,
  HttpRouter.cors({ maxAge: 86400 }),
  BodyLimit,
  ResponseCompression,
)

export const serverLayer = (config: ServerConfig["Service"]) =>
  Layer.mergeAll(HttpRouter.serve(RoutesLive, { disableListenLog: true, disableLogger: true }), Hubs.dialIn, Discovery.responder).pipe(
    Layer.provideMerge(NodeHttpServer.layer(createServer, { port: config.port, host: config.host, websocket: websocketOptions })),
    Layer.provideMerge(AreasLive),
    Layer.provideMerge(PlatformLive),
    Layer.provideMerge(NodeServices.layer),
  )
