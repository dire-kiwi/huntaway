import { Schema } from "effect"
import { Tool } from "effect/ai"
import { ExperimentId, HostEffort, HostRole, ImageGenerator, PermissionMode, RuleDecision, SwitchScope } from "@huntaway/contracts"
import { Blank } from "../tool.ts"
import { ann, boardDef, opt, optAnn, optBool, optStr, optStrArr, PLAN_READ, str } from "../toolHelpers.ts"
import { optProfile, PROJECT_ONE } from "./common.ts"

const sDef = <const Name extends string, const Fields extends Schema.Struct.Fields>(name: Name, description: string, fields: Fields) =>
  boardDef(name, description, fields)
const roDef = <const Name extends string, const Fields extends Schema.Struct.Fields>(name: Name, description: string, fields: Fields) =>
  boardDef(name, description, fields, PLAN_READ).annotate(Tool.Readonly, true)
const optBlank = <S extends Schema.Top>(s: S, description: string) => optAnn(Schema.Union([s, Blank]), description)

const ReviewerArg = Schema.Struct({
  claude_config_id: optStr(),
  model: optStr(),
  effort: optStr(),
  name: optStr(),
  skills: optStrArr(),
  prompt: optStr(),
})
export type ReviewerInput = typeof ReviewerArg.Type

const TerminalToolArg = Schema.Struct({
  id: optStr("Existing tool id to preserve, or omit for a new one"),
  name: str("Display name shown in the terminal toolbar (e.g. lazygit)"),
  command: str("Command executed in the task's terminal"),
})

const reason = optStr("Why you're making this change, shown to the user when approval is required")
const profileRef = optStr("Profile id or name; defaults to your own profile")
const projFields = { project_id: str(PROJECT_ONE), profile: optProfile }
const ownerFields = {
  project_id: optStr("Project id, key or name for per-project tools; omit for host-wide global skills/MCP servers"),
  profile: optProfile,
}
const skillId = str("The skill's id (see get_agent_tools)")
const mcpId = str("The MCP server's id (see get_agent_tools)")
const McpServerConfigArg = ann(
  Schema.Record(Schema.String, Schema.Unknown),
  "MCP server config object as in mcp.json: { type?: 'stdio'|'http'|'sse', command?, args?, env?, url?, headers? }",
)

export const GetHostSettings = roDef(
  "get_host_settings",
  "Read this host's global Huntaway settings (default model, effort, permission mode, image generator, scratch host, terminal tools, public URL, SOCKS proxy, prereleases, settings sync, experiments, host role), available experiments with descriptions, default project prompts, and available agent configs.",
  {},
)

export const UpdateHostSettings = sDef(
  "update_host_settings",
  "Update this host's global Huntaway settings; leave out fields to keep. An empty string clears default_model, default_effort, default_permission_mode, image_generator, scratch_host, public_url or socks_proxy back to null. Use enable_experiments / disable_experiments to toggle individual experiments without affecting others, or experiments to replace the whole list. Changing default_permission_mode, terminal_tools, public_url, socks_proxy or role asks the user to approve first (explain why in reason).",
  {
    default_model: optStr("Host default model when thread/project/profile pick none; empty string clears"),
    default_effort: optBlank(HostEffort, "Host default effort; empty string clears"),
    default_permission_mode: optBlank(PermissionMode, "Needs approval. Host default permission mode; empty string clears to default (Ask)"),
    image_generator: optBlank(ImageGenerator, "Default image generator backend (antigravity or gpt_image); empty string clears to automatic"),
    scratch_host: optStr("Linked host id where scratch tasks run; empty string clears"),
    terminal_tools: optAnn(Schema.Array(TerminalToolArg), "Needs approval. Replaces the list of terminal shortcut tools"),
    public_url: optStr("Needs approval. External http(s) URL for webhooks and docs; empty string clears"),
    socks_proxy: optStr("Needs approval. socks5://host:port proxy for previews/browser; empty string clears"),
    release_prereleases: optBool("Whether release checks include prereleases"),
    settings_sync: optBool("Whether settings sync with linked hosts is enabled"),
    experiments: optAnn(Schema.Array(ExperimentId), "Replaces the whole list of enabled experiments (prefer enable_experiments / disable_experiments)"),
    enable_experiments: optAnn(Schema.Array(ExperimentId), "Experiments to switch on (keeps existing ones)"),
    disable_experiments: optAnn(Schema.Array(ExperimentId), "Experiments to switch off (keeps the rest)"),
    role: optAnn(HostRole, "Needs approval. Host role: projects (runs agents/projects) or access (hub/gateway only)"),
    reason,
  },
)

export const ListProfiles = roDef(
  "list_profiles",
  "List the profiles on this host that this assistant can reach (its own profile and any profiles granting agent_access) with their settings (default model, output style, agent configs, agent access, GitHub account, clone dir, reviewers, summarizers, merge/PR approval defaults, assistant/threads configs, telemetry, tint).",
  {},
)

export const UpdateProfile = sDef(
  "update_profile",
  "Update a reachable profile's settings (defaults to your own profile); leave out fields to keep. An empty string clears default_model, default_output_style, github_account, clone_dir, assistant_host, assistant_config_id, threads_config_id or tint to null. Changing agent_access, github_account, claude_config_ids, assistant_host, assistant_config_id, threads_config_id or clone_dir asks the user to approve first (explain why in reason).",
  {
    profile: optStr("Profile id or name (must be your own or grant agent_access); defaults to your own profile"),
    name: optStr("Profile display name"),
    default_model: optStr("Profile default model; empty string clears"),
    default_output_style: optStr("Profile default Claude output style; empty string clears"),
    agent_access: optStrArr("Needs approval. Names of other profiles whose agents may use this board ('*' for all)"),
    github_account: optStr("Needs approval. GitHub login (or HOST/LOGIN) for gh tools; empty string clears"),
    clone_dir: optStr("Needs approval. Default folder for cloning repositories; empty string clears"),
    asana_enabled: optBool("Whether Asana integration is enabled for this profile"),
    limit_wait: optBool("Wait in In progress when a run hits its usage limit and resume on reset"),
    limit_switch: optBool("Start new tasks on the next config with usage remaining"),
    reviewers: optAnn(Schema.NullOr(Schema.Array(ReviewerArg).check(Schema.isMaxLength(6))), "Default reviewers for projects; [] or null uses default"),
    summarizers: optAnn(Schema.NullOr(Schema.Array(ReviewerArg)), "Default summarizers for projects; [] or null clears"),
    merge_approval: optBool("Require user approval of a summary before merging"),
    require_pr_approval: optBool("Require an approving GitHub PR review before Ready for merge"),
    claude_config_ids: optStrArr("Needs approval. Agent config ids this profile can use (first is default)"),
    assistant_host: optStr("Needs approval. Linked host id where this profile's assistant runs; empty string for this host"),
    assistant_config_id: optStr("Needs approval. Agent config id for the assistant and routines; empty string for default"),
    threads_config_id: optStr("Needs approval. Agent config id for pens threads; empty string for default"),
    telemetry: optBool("Send this profile's task events to telemetry"),
    telemetry_titles: optBool("Include task titles in telemetry"),
    tint: optStr("Theme tint as #rrggbb; empty string clears to stock theme"),
    reason,
  },
)

export const GetApprovalRules = roDef(
  "get_approval_rules",
  "Read a profile's assistant approval rules (allow / ask / never patterns, routine expiry_minutes, and the defaults).",
  { profile: profileRef },
)

export const SetApprovalRules = sDef(
  "set_approval_rules",
  "Update a profile's assistant approval rules (rules list, expiry_minutes, or reset: true to restore defaults). Always asks the user to approve first (explain why in reason).",
  {
    profile: profileRef,
    rules: opt(Schema.Array(Schema.Struct({ tool: str("Tool name or wildcard pattern (e.g. Bash, mcp__google__*send*)"), decision: RuleDecision }))),
    expiry_minutes: optAnn(
      Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 7 * 24 * 60 })),
      "Minutes before an unanswered routine prompt expires (0 for never)",
    ),
    reset: optBool("Reset this profile's approval rules back to the defaults"),
    reason,
  },
)

export const SettingsListProjects = roDef(
  "list_projects",
  "List projects on this host (optionally including archived projects). Returns each project's id, key, name, repo_path, profile, archived status, group_name, model, and permission_mode.",
  { profile: optProfile, include_archived: optBool("Also include archived projects (default false)") },
)

export const SettingsGetProject = roDef(
  "get_project",
  "Get all settings of a project on this host, including prompts, reviewers, summarizers, PR settings, scripts, and worktree configuration.",
  projFields,
)

export const GetAgentTools = roDef(
  "get_agent_tools",
  "Read skills and MCP servers configured in Huntaway. Omit project_id for host-wide global skills, global MCP servers, skill sources, and profile switches; pass project_id for a project's own skills/MCP servers, disabled external skills/MCP servers, seen tools, and switches.",
  ownerFields,
)

export const UpdateProjectAgentTools = sDef(
  "update_project_agent_tools",
  "Turn external skills or MCP servers off (or back on) for a project by setting its disabled_skills and/or disabled_mcp_servers lists (each replaces the whole list when given). The board's own huntaway server cannot be disabled.",
  {
    ...projFields,
    disabled_skills: optStrArr("Names of external skills disabled for this project"),
    disabled_mcp_servers: optStrArr("Names of external/built-in MCP servers disabled for this project"),
  },
)

export const SetAgentToolSwitch = sDef(
  "set_agent_tool_switch",
  "Switch a global skill, global MCP server (item_id), or every skill of a skill source (source_id) on or off for a profile (default) or project (override; enabled: null inherits the profile default). Enabling a global MCP server asks the user to approve first.",
  {
    scope: ann(SwitchScope, "'profile' (profile default) or 'project' (project override)"),
    scope_id: str("Profile id/name (when scope is 'profile') or project id/key/name (when scope is 'project')"),
    profile: optProfile,
    item_id: optStr("Global skill id or global MCP server id"),
    source_id: optStr("Skill source id (switches all skills from that source)"),
    enabled: ann(Schema.NullOr(Schema.Boolean), "true to enable, false to disable, or null to clear a project override back to profile default"),
    reason,
  },
)

export const AddSkill = sDef(
  "add_skill",
  "Add a new skill (SKILL.md with frontmatter name and description) globally (omit project_id) or to a specific project.",
  {
    ...ownerFields,
    content: str("Full SKILL.md content including YAML frontmatter with name and description"),
    enabled: optBool("For a project skill: whether it is enabled (default true)"),
  },
)

export const UpdateSkill = sDef("update_skill", "Update an existing global (omit project_id) or per-project skill's SKILL.md content and/or enabled flag.", {
  ...ownerFields,
  id: skillId,
  content: optStr("Updated SKILL.md content"),
  enabled: optBool("For a project skill: whether it is enabled"),
})

export const RemoveSkill = sDef("remove_skill", "Remove a global (omit project_id) or per-project skill by id.", { ...ownerFields, id: skillId })

export const AddMcpServer = sDef(
  "add_mcp_server",
  "Add an MCP server globally (omit project_id) or to a specific project. Always asks the user to approve first (explain why in reason).",
  {
    ...ownerFields,
    name: str("Server name (used in mcp__<name>__<tool>)"),
    config: McpServerConfigArg,
    enabled: optBool("For a project server: whether it is enabled (default true)"),
    auto_allow: optBool("Whether its tools run without asking (default false)"),
    reason,
  },
)

export const UpdateMcpServer = sDef(
  "update_mcp_server",
  "Update an existing global (omit project_id) or per-project MCP server. Always asks the user to approve first (explain why in reason).",
  { ...ownerFields, id: mcpId, name: optStr(), config: opt(McpServerConfigArg), enabled: optBool(), auto_allow: optBool(), reason },
)

export const RemoveMcpServer = sDef(
  "remove_mcp_server",
  "Remove a global (omit project_id) or per-project MCP server by id. Always asks the user to approve first (explain why in reason).",
  { ...ownerFields, id: mcpId, reason },
)
