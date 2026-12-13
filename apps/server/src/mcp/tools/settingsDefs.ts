import { Schema } from "effect"
import { Tool } from "effect/ai"
import { ExperimentId, HostEffort, HostRole, ImageGenerator, PermissionMode, RuleDecision, SwitchScope } from "@huntaway/contracts"
import { Blank, ForPlanning, Rerunnable } from "../tool.ts"
import { Json, PROJECT_ONE, ProfileArg } from "./common.ts"

// HE-164: Tool definitions for the dedicated `settings` MCP server, offered only to the profile's assistant (for its
// dedicated settings agent). Read-only tools are marked `Tool.Readonly`, `Rerunnable`, and `ForPlanning`.

const ReviewerArg = Schema.Struct({
  claude_config_id: Schema.optionalKey(Schema.String),
  model: Schema.optionalKey(Schema.String),
  effort: Schema.optionalKey(Schema.String),
  name: Schema.optionalKey(Schema.String),
  skills: Schema.optionalKey(Schema.Array(Schema.String)),
  prompt: Schema.optionalKey(Schema.String),
})

const TerminalToolArg = Schema.Struct({
  id: Schema.optionalKey(Schema.String.annotate({ description: "Existing tool id to preserve, or omit for a new one" })),
  name: Schema.String.annotate({ description: "Display name shown in the terminal toolbar (e.g. lazygit)" }),
  command: Schema.String.annotate({ description: "Command executed in the task's terminal" }),
})

const ReasonArg = Schema.String.annotate({ description: "Why you're making this change, shown to the user when approval is required" })

const OwnerProjectArg = Schema.String.annotate({
  description: "Project id, key or name for per-project tools; omit for host-wide global skills/MCP servers",
})

export const GetHostSettings = Tool.make("get_host_settings", {
  description:
    "Read this host's global Huntaway settings (default model, effort, permission mode, image generator, scratch host, terminal tools, public URL, SOCKS proxy, prereleases, settings sync, experiments, host role), available experiments with descriptions, default project prompts, and available agent configs.",
  parameters: Schema.Struct({}),
  success: Json,
})
  .annotate(Tool.Readonly, true)
  .annotate(Rerunnable, true)
  .annotate(ForPlanning, true)

export const UpdateHostSettings = Tool.make("update_host_settings", {
  description:
    "Update this host's global Huntaway settings; leave out fields to keep. An empty string clears default_model, default_effort, default_permission_mode, image_generator, scratch_host, public_url or socks_proxy back to null. Use enable_experiments / disable_experiments to toggle individual experiments without affecting others, or experiments to replace the whole list. Changing default_permission_mode, terminal_tools, public_url, socks_proxy or role asks the user to approve first (explain why in reason).",
  parameters: Schema.Struct({
    default_model: Schema.optionalKey(Schema.String.annotate({ description: "Host default model when thread/project/profile pick none; empty string clears" })),
    default_effort: Schema.optionalKey(Schema.Union([HostEffort, Blank]).annotate({ description: "Host default effort; empty string clears" })),
    default_permission_mode: Schema.optionalKey(
      Schema.Union([PermissionMode, Blank]).annotate({ description: "Needs approval. Host default permission mode; empty string clears to default (Ask)" }),
    ),
    image_generator: Schema.optionalKey(
      Schema.Union([ImageGenerator, Blank]).annotate({
        description: "Default image generator backend (antigravity or gpt_image); empty string clears to automatic",
      }),
    ),
    scratch_host: Schema.optionalKey(Schema.String.annotate({ description: "Linked host id where scratch tasks run; empty string clears" })),
    terminal_tools: Schema.optionalKey(Schema.Array(TerminalToolArg).annotate({ description: "Needs approval. Replaces the list of terminal shortcut tools" })),
    public_url: Schema.optionalKey(Schema.String.annotate({ description: "Needs approval. External http(s) URL for webhooks and docs; empty string clears" })),
    socks_proxy: Schema.optionalKey(
      Schema.String.annotate({ description: "Needs approval. socks5://host:port proxy for previews/browser; empty string clears" }),
    ),
    release_prereleases: Schema.optionalKey(Schema.Boolean.annotate({ description: "Whether release checks include prereleases" })),
    settings_sync: Schema.optionalKey(Schema.Boolean.annotate({ description: "Whether settings sync with linked hosts is enabled" })),
    experiments: Schema.optionalKey(
      Schema.Array(ExperimentId).annotate({ description: "Replaces the whole list of enabled experiments (prefer enable_experiments / disable_experiments)" }),
    ),
    enable_experiments: Schema.optionalKey(Schema.Array(ExperimentId).annotate({ description: "Experiments to switch on (keeps existing ones)" })),
    disable_experiments: Schema.optionalKey(Schema.Array(ExperimentId).annotate({ description: "Experiments to switch off (keeps the rest)" })),
    role: Schema.optionalKey(HostRole.annotate({ description: "Needs approval. Host role: projects (runs agents/projects) or access (hub/gateway only)" })),
    reason: Schema.optionalKey(ReasonArg),
  }),
  success: Json,
})

export const ListProfiles = Tool.make("list_profiles", {
  description:
    "List the profiles on this host that this assistant can reach (its own profile and any profiles granting agent_access) with their settings (default model, output style, agent configs, agent access, GitHub account, clone dir, reviewers, summarizers, merge/PR approval defaults, assistant/threads configs, telemetry, tint).",
  parameters: Schema.Struct({}),
  success: Json,
})
  .annotate(Tool.Readonly, true)
  .annotate(Rerunnable, true)
  .annotate(ForPlanning, true)

export const UpdateProfile = Tool.make("update_profile", {
  description:
    "Update a reachable profile's settings (defaults to your own profile); leave out fields to keep. An empty string clears default_model, default_output_style, github_account, clone_dir, assistant_host, assistant_config_id, threads_config_id or tint to null. Changing agent_access, github_account, claude_config_ids, assistant_host, assistant_config_id, threads_config_id or clone_dir asks the user to approve first (explain why in reason).",
  parameters: Schema.Struct({
    profile: Schema.optionalKey(
      Schema.String.annotate({ description: "Profile id or name (must be your own or grant agent_access); defaults to your own profile" }),
    ),
    name: Schema.optionalKey(Schema.String.annotate({ description: "Profile display name" })),
    default_model: Schema.optionalKey(Schema.String.annotate({ description: "Profile default model; empty string clears" })),
    default_output_style: Schema.optionalKey(Schema.String.annotate({ description: "Profile default Claude output style; empty string clears" })),
    agent_access: Schema.optionalKey(
      Schema.Array(Schema.String).annotate({ description: "Needs approval. Names of other profiles whose agents may use this board ('*' for all)" }),
    ),
    github_account: Schema.optionalKey(
      Schema.String.annotate({ description: "Needs approval. GitHub login (or HOST/LOGIN) for gh tools; empty string clears" }),
    ),
    clone_dir: Schema.optionalKey(Schema.String.annotate({ description: "Needs approval. Default folder for cloning repositories; empty string clears" })),
    asana_enabled: Schema.optionalKey(Schema.Boolean.annotate({ description: "Whether Asana integration is enabled for this profile" })),
    limit_wait: Schema.optionalKey(Schema.Boolean.annotate({ description: "Wait in In progress when a run hits its usage limit and resume on reset" })),
    limit_switch: Schema.optionalKey(Schema.Boolean.annotate({ description: "Start new tasks on the next config with usage remaining" })),
    reviewers: Schema.optionalKey(
      Schema.NullOr(Schema.Array(ReviewerArg).check(Schema.isMaxLength(6))).annotate({
        description: "Default reviewers for projects; [] or null uses default",
      }),
    ),
    summarizers: Schema.optionalKey(Schema.NullOr(Schema.Array(ReviewerArg)).annotate({ description: "Default summarizers for projects; [] or null clears" })),
    merge_approval: Schema.optionalKey(Schema.Boolean.annotate({ description: "Require user approval of a summary before merging" })),
    require_pr_approval: Schema.optionalKey(Schema.Boolean.annotate({ description: "Require an approving GitHub PR review before Ready for merge" })),
    claude_config_ids: Schema.optionalKey(
      Schema.Array(Schema.String).annotate({ description: "Needs approval. Agent config ids this profile can use (first is default)" }),
    ),
    assistant_host: Schema.optionalKey(
      Schema.String.annotate({ description: "Needs approval. Linked host id where this profile's assistant runs; empty string for this host" }),
    ),
    assistant_config_id: Schema.optionalKey(
      Schema.String.annotate({ description: "Needs approval. Agent config id for the assistant and routines; empty string for default" }),
    ),
    threads_config_id: Schema.optionalKey(
      Schema.String.annotate({ description: "Needs approval. Agent config id for pens threads; empty string for default" }),
    ),
    telemetry: Schema.optionalKey(Schema.Boolean.annotate({ description: "Send this profile's task events to telemetry" })),
    telemetry_titles: Schema.optionalKey(Schema.Boolean.annotate({ description: "Include task titles in telemetry" })),
    tint: Schema.optionalKey(Schema.String.annotate({ description: "Theme tint as #rrggbb; empty string clears to stock theme" })),
    reason: Schema.optionalKey(ReasonArg),
  }),
  success: Json,
})

export const GetApprovalRules = Tool.make("get_approval_rules", {
  description: "Read a profile's assistant approval rules (allow / ask / never patterns, routine expiry_minutes, and the defaults).",
  parameters: Schema.Struct({
    profile: Schema.optionalKey(Schema.String.annotate({ description: "Profile id or name; defaults to your own profile" })),
  }),
  success: Json,
})
  .annotate(Tool.Readonly, true)
  .annotate(Rerunnable, true)
  .annotate(ForPlanning, true)

export const SetApprovalRules = Tool.make("set_approval_rules", {
  description:
    "Update a profile's assistant approval rules (rules list, expiry_minutes, or reset: true to restore defaults). Always asks the user to approve first (explain why in reason).",
  parameters: Schema.Struct({
    profile: Schema.optionalKey(Schema.String.annotate({ description: "Profile id or name; defaults to your own profile" })),
    rules: Schema.optionalKey(
      Schema.Array(
        Schema.Struct({
          tool: Schema.String.annotate({ description: "Tool name or wildcard pattern (e.g. Bash, mcp__google__*send*)" }),
          decision: RuleDecision,
        }),
      ),
    ),
    expiry_minutes: Schema.optionalKey(
      Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 7 * 24 * 60 })).annotate({
        description: "Minutes before an unanswered routine prompt expires (0 for never)",
      }),
    ),
    reset: Schema.optionalKey(Schema.Boolean.annotate({ description: "Reset this profile's approval rules back to the defaults" })),
    reason: Schema.optionalKey(ReasonArg),
  }),
  success: Json,
})

export const SettingsListProjects = Tool.make("list_projects", {
  description:
    "List projects on this host (optionally including archived projects). Returns each project's id, key, name, repo_path, profile, archived status, group_name, model, and permission_mode.",
  parameters: Schema.Struct({
    profile: Schema.optionalKey(ProfileArg),
    include_archived: Schema.optionalKey(Schema.Boolean.annotate({ description: "Also include archived projects (default false)" })),
  }),
  success: Json,
})
  .annotate(Tool.Readonly, true)
  .annotate(Rerunnable, true)
  .annotate(ForPlanning, true)

export const SettingsGetProject = Tool.make("get_project", {
  description: "Get all settings of a project on this host, including prompts, reviewers, summarizers, PR settings, scripts, and worktree configuration.",
  parameters: Schema.Struct({
    project_id: Schema.String.annotate({ description: PROJECT_ONE }),
    profile: Schema.optionalKey(ProfileArg),
  }),
  success: Json,
})
  .annotate(Tool.Readonly, true)
  .annotate(Rerunnable, true)
  .annotate(ForPlanning, true)

export const GetAgentTools = Tool.make("get_agent_tools", {
  description:
    "Read skills and MCP servers configured in Huntaway. Omit project_id for host-wide global skills, global MCP servers, skill sources, and profile switches; pass project_id for a project's own skills/MCP servers, disabled external skills/MCP servers, seen tools, and switches.",
  parameters: Schema.Struct({
    project_id: Schema.optionalKey(OwnerProjectArg),
    profile: Schema.optionalKey(ProfileArg),
  }),
  success: Json,
})
  .annotate(Tool.Readonly, true)
  .annotate(Rerunnable, true)
  .annotate(ForPlanning, true)

export const UpdateProjectAgentTools = Tool.make("update_project_agent_tools", {
  description:
    "Turn external skills or MCP servers off (or back on) for a project by setting its disabled_skills and/or disabled_mcp_servers lists (each replaces the whole list when given). The board's own huntaway server cannot be disabled.",
  parameters: Schema.Struct({
    project_id: Schema.String.annotate({ description: PROJECT_ONE }),
    profile: Schema.optionalKey(ProfileArg),
    disabled_skills: Schema.optionalKey(Schema.Array(Schema.String).annotate({ description: "Names of external skills disabled for this project" })),
    disabled_mcp_servers: Schema.optionalKey(
      Schema.Array(Schema.String).annotate({ description: "Names of external/built-in MCP servers disabled for this project" }),
    ),
  }),
  success: Json,
})

export const SetAgentToolSwitch = Tool.make("set_agent_tool_switch", {
  description:
    "Switch a global skill, global MCP server (item_id), or every skill of a skill source (source_id) on or off for a profile (default) or project (override; enabled: null inherits the profile default). Enabling a global MCP server asks the user to approve first.",
  parameters: Schema.Struct({
    scope: SwitchScope.annotate({ description: "'profile' (profile default) or 'project' (project override)" }),
    scope_id: Schema.String.annotate({ description: "Profile id/name (when scope is 'profile') or project id/key/name (when scope is 'project')" }),
    profile: Schema.optionalKey(ProfileArg),
    item_id: Schema.optionalKey(Schema.String.annotate({ description: "Global skill id or global MCP server id" })),
    source_id: Schema.optionalKey(Schema.String.annotate({ description: "Skill source id (switches all skills from that source)" })),
    enabled: Schema.NullOr(Schema.Boolean).annotate({
      description: "true to enable, false to disable, or null to clear a project override back to profile default",
    }),
    reason: Schema.optionalKey(ReasonArg),
  }),
  success: Json,
})

export const AddSkill = Tool.make("add_skill", {
  description: "Add a new skill (SKILL.md with frontmatter name and description) globally (omit project_id) or to a specific project.",
  parameters: Schema.Struct({
    project_id: Schema.optionalKey(OwnerProjectArg),
    profile: Schema.optionalKey(ProfileArg),
    content: Schema.String.annotate({ description: "Full SKILL.md content including YAML frontmatter with name and description" }),
    enabled: Schema.optionalKey(Schema.Boolean.annotate({ description: "For a project skill: whether it is enabled (default true)" })),
  }),
  success: Json,
})

export const UpdateSkill = Tool.make("update_skill", {
  description: "Update an existing global (omit project_id) or per-project skill's SKILL.md content and/or enabled flag.",
  parameters: Schema.Struct({
    project_id: Schema.optionalKey(OwnerProjectArg),
    profile: Schema.optionalKey(ProfileArg),
    id: Schema.String.annotate({ description: "The skill's id (see get_agent_tools)" }),
    content: Schema.optionalKey(Schema.String.annotate({ description: "Updated SKILL.md content" })),
    enabled: Schema.optionalKey(Schema.Boolean.annotate({ description: "For a project skill: whether it is enabled" })),
  }),
  success: Json,
})

export const RemoveSkill = Tool.make("remove_skill", {
  description: "Remove a global (omit project_id) or per-project skill by id.",
  parameters: Schema.Struct({
    project_id: Schema.optionalKey(OwnerProjectArg),
    profile: Schema.optionalKey(ProfileArg),
    id: Schema.String.annotate({ description: "The skill's id (see get_agent_tools)" }),
  }),
  success: Json,
})

const McpServerConfigArg = Schema.Record(Schema.String, Schema.Unknown).annotate({
  description: "MCP server config object as in mcp.json: { type?: 'stdio'|'http'|'sse', command?, args?, env?, url?, headers? }",
})

export const AddMcpServer = Tool.make("add_mcp_server", {
  description: "Add an MCP server globally (omit project_id) or to a specific project. Always asks the user to approve first (explain why in reason).",
  parameters: Schema.Struct({
    project_id: Schema.optionalKey(OwnerProjectArg),
    profile: Schema.optionalKey(ProfileArg),
    name: Schema.String.annotate({ description: "Server name (used in mcp__<name>__<tool>)" }),
    config: McpServerConfigArg,
    enabled: Schema.optionalKey(Schema.Boolean.annotate({ description: "For a project server: whether it is enabled (default true)" })),
    auto_allow: Schema.optionalKey(Schema.Boolean.annotate({ description: "Whether its tools run without asking (default false)" })),
    reason: Schema.optionalKey(ReasonArg),
  }),
  success: Json,
})

export const UpdateMcpServer = Tool.make("update_mcp_server", {
  description: "Update an existing global (omit project_id) or per-project MCP server. Always asks the user to approve first (explain why in reason).",
  parameters: Schema.Struct({
    project_id: Schema.optionalKey(OwnerProjectArg),
    profile: Schema.optionalKey(ProfileArg),
    id: Schema.String.annotate({ description: "The MCP server's id (see get_agent_tools)" }),
    name: Schema.optionalKey(Schema.String),
    config: Schema.optionalKey(McpServerConfigArg),
    enabled: Schema.optionalKey(Schema.Boolean),
    auto_allow: Schema.optionalKey(Schema.Boolean),
    reason: Schema.optionalKey(ReasonArg),
  }),
  success: Json,
})

export const RemoveMcpServer = Tool.make("remove_mcp_server", {
  description: "Remove a global (omit project_id) or per-project MCP server by id. Always asks the user to approve first (explain why in reason).",
  parameters: Schema.Struct({
    project_id: Schema.optionalKey(OwnerProjectArg),
    profile: Schema.optionalKey(ProfileArg),
    id: Schema.String.annotate({ description: "The MCP server's id (see get_agent_tools)" }),
    reason: Schema.optionalKey(ReasonArg),
  }),
  success: Json,
})
