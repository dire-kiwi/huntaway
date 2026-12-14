import { RpcSerialization } from "effect/rpc"
import { AgentToolsRpcs, AssistantRpcs, AutomationRpcs, GuideRpcs, LearningRpcs, WorkflowRpcs } from "./agents.ts"
import { AnalyticsRpcs } from "./analytics.ts"
import { AdminRpcs, BoardRpcs, HostRpcGroup, PublicRpcs, SettingsSyncRpcs, TelemetryRpcs } from "./board.ts"
import { CheckpointRpcs, GitRpcs } from "./git.ts"
import { BrowserRpcs, DesktopRpcs, PluginRpcs, SpacesRpcs, SpeechRpcs, TeleportRpcs, TerminalRpcs } from "./interactive.ts"
import { HubHostRpcs, LinkRpcs, PushRpcs, ToolRpcs } from "./network.ts"
import { ApprovalRulesRpcs, AttachmentRpcs, FanoutRpcs, ImageRpcs, PermissionRpcs, TaskDocumentRpcs, TaskRpcs, ThreadRpcs } from "./tasks.ts"
import { AsanaRpcs, ConfigArchiveRpcs, ConfigRpcs, GithubRepoRpcs, PenRpcs, ProfileRpcs, ProjectRpcs } from "./workspace.ts"

export const RPC_MAX_MESSAGE = 512 * 1024 * 1024
export const RpcNdjson = RpcSerialization.layerNdjsonWith({ maxBufferSize: RPC_MAX_MESSAGE })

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
  TerminalRpcs,
  BrowserRpcs,
  AsanaRpcs,
  ConfigArchiveRpcs,
  FanoutRpcs,
  GithubRepoRpcs,
  DesktopRpcs,
  SpacesRpcs,
  TeleportRpcs,
  AgentToolsRpcs,
  PushRpcs,
  TaskDocumentRpcs,
  AutomationRpcs,
  AssistantRpcs,
  WorkflowRpcs,
  TelemetryRpcs,
  AnalyticsRpcs,
  PluginRpcs,
  SpeechRpcs,
  LearningRpcs,
  GuideRpcs,
  ImageRpcs,
)
export type HostRpcs = typeof HostRpcs

export { PublicRpcs }

export const PeerRpcs = HostRpcs.merge(LinkRpcs, HubHostRpcs)
export type PeerRpcs = typeof PeerRpcs
