// 6.4
import { AgentToolsRpcs } from "./agentTools.ts"
import { AdminRpcs } from "./admin.ts"
import { ApprovalRulesRpcs } from "./approvalRules.ts"
import { LinkRpcs } from "./link.ts"
// 6.7
import { AssistantRpcs } from "./assistant.ts"
import { AttachmentRpcs } from "./attachments.ts"
// 6.5
import { AutomationRpcs } from "./automations.ts"
import { BoardRpcs } from "./board.ts"
import { CheckpointRpcs } from "./checkpoints.ts"
// 6.10: computer use.
import { DesktopRpcs } from "./desktop.ts"
import { SpacesRpcs } from "./spaces.ts"
import { TeleportRpcs } from "./teleport.ts"
import { GitRpcs } from "./git.ts"
import { HostRpcGroup } from "./host.ts"
import { HubHostRpcs } from "./hub.ts"
import { PenRpcs } from "./pens.ts"
import { PermissionRpcs } from "./permissions.ts"
import { ConfigRpcs, ProfileRpcs } from "./profiles.ts"
import { ProjectRpcs } from "./projects.ts"
// 6.8: the hub's, served by the host until hubs come (M7).
import { PushRpcs } from "./push.ts"
import { SettingsSyncRpcs } from "./settingsSync.ts"
import { TaskRpcs } from "./tasks.ts"
// 6.1: terminals.
import { TerminalRpcs } from "./terminal.ts"
import { TaskDocumentRpcs } from "./taskDocuments.ts"
// 6.9: telemetry and analytics.
import { AnalyticsRpcs } from "./analytics.ts"
import { TelemetryRpcs } from "./telemetry.ts"
import { ThreadRpcs } from "./threads.ts"
// 6.11: Asana, config archives, fan-outs, adding a project from GitHub.
import { AsanaRpcs } from "./asana.ts"
import { ConfigArchiveRpcs } from "./configArchives.ts"
import { FanoutRpcs } from "./fanout.ts"
import { GithubRepoRpcs } from "./githubRepos.ts"
import { ToolRpcs } from "./tools.ts"
import { WorkflowRpcs } from "./workflows.ts"
// HE-34
import { PluginRpcs } from "./plugins.ts"
// HE-62: each task's web browser.
import { BrowserRpcs } from "./browser.ts"
// HE-89: dictation.
import { SpeechRpcs } from "./speech.ts"
// HE-127: learning subjects.
import { LearningRpcs } from "./learning.ts"
// HE-137: a subject's guide.
import { GuideRpcs } from "./learningGuide.ts"
// HE-148: the images agents generated.
import { ImageRpcs } from "./images.ts"

/** Every group a host serves about itself (docs/plan/05-protocol.md, The contract package). */
export const HostRpcs = HostRpcGroup.merge(
  BoardRpcs,
  ProfileRpcs,
  ConfigRpcs,
  ProjectRpcs,
  TaskRpcs,
  PenRpcs,
  AttachmentRpcs,
  ApprovalRulesRpcs,
  ThreadRpcs,
  PermissionRpcs,
  SettingsSyncRpcs,
  AdminRpcs,
  ToolRpcs,
  CheckpointRpcs,
  GitRpcs,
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
  // HE-49: teleport sign-ins into a Space.
  TeleportRpcs,
  AgentToolsRpcs,
  PushRpcs,
  TaskDocumentRpcs,
  // 6.5
  AutomationRpcs,
  // 6.3
  // 6.7
  AssistantRpcs,
  // 6.6
  WorkflowRpcs,
  // 6.9
  TelemetryRpcs,
  AnalyticsRpcs,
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
export type HostRpcs = typeof HostRpcs

/** What a client of its own board can call: `HostRpcs` and `PublicRpcs` (`HubRpcs` joins with the hosts, M7). */
export { PublicRpcs } from "./public.ts"

/**
 * What a hub calls on a host it links: the host's own groups, `link.*` (docs/plan/08-hosts.md), and the host's own
 * directory of hosts (`hub.hosts.list`), which discovery reads for the hosts a linked host links.
 */
export const PeerRpcs = HostRpcs.merge(LinkRpcs, HubHostRpcs)
export type PeerRpcs = typeof PeerRpcs
