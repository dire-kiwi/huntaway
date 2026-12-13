import { canRunAgents } from "@huntaway/client"
import { Archive, Bell, Blocks, Bot, FlaskConical, KeyRound, Keyboard, Mic, Network, Puzzle, Server, Users, Wifi } from "lucide-react"
import type { ReactNode } from "react"
import { useBoard } from "../../state/board"
import { navigate } from "../../state/route"
import { profileNames } from "../boardHelpers"
import { NotificationsPanel } from "../layout/Notifications"
import { GlobalAgentToolsPanel } from "./agentTools/GlobalAgentToolsPanel"
import { ArchivedProjectsPanel } from "./ArchivedProjects"
import { ClaudeConfigsPanel, configHosts } from "./ClaudeConfigs"
import { ProfilesPanel } from "./hosts/ProfileForm"
import { AssistantsPanel, ExperimentsPanel, HostsPanel, NetworkPanel, PluginsPanel, ShortcutsPanel, VoicePanel } from "./panels"
import { SettingsShell } from "./parts"
import { ServerPanel } from "./Server"

type SettingsTab =
  | "hosts"
  | "configs"
  | "profiles"
  | "assistant"
  | "tools"
  | "plugins"
  | "notifications"
  | "shortcuts"
  | "voice"
  | "archived"
  | "server"
  | "network"
  | "experiments"

const TAB_GROUPS: ReadonlyArray<ReadonlyArray<{ id: SettingsTab; label: string; icon: ReactNode; panel: () => ReactNode }>> = [
  [
    { id: "hosts", label: "Hosts", icon: <Network size={14} />, panel: () => <HostsPanel /> },
    { id: "profiles", label: "Profiles", icon: <Users size={14} />, panel: () => <ProfilesPanel /> },
    { id: "archived", label: "Archived projects", icon: <Archive size={14} />, panel: () => <ArchivedProjectsPanel /> },
  ],
  [
    { id: "configs", label: "Agent configs", icon: <KeyRound size={14} />, panel: () => <ClaudeConfigsPanel /> },
    { id: "tools", label: "Skills and MCP", icon: <Puzzle size={14} />, panel: () => <GlobalAgentToolsPanel /> },
    { id: "plugins", label: "Plugins", icon: <Blocks size={14} />, panel: () => <PluginsPanel /> },
    { id: "assistant", label: "Assistant", icon: <Bot size={14} />, panel: () => <AssistantsPanel /> },
  ],
  [
    { id: "notifications", label: "Notifications", icon: <Bell size={14} />, panel: () => <NotificationsPanel /> },
    { id: "shortcuts", label: "Keyboard shortcuts", icon: <Keyboard size={14} />, panel: () => <ShortcutsPanel /> },
    { id: "voice", label: "Voice input", icon: <Mic size={14} />, panel: () => <VoicePanel /> },
  ],
  [
    { id: "server", label: "Server", icon: <Server size={14} />, panel: () => <ServerPanel /> },
    { id: "network", label: "Network access", icon: <Wifi size={14} />, panel: () => <NetworkPanel /> },
    { id: "experiments", label: "Experiments", icon: <FlaskConical size={14} />, panel: () => <ExperimentsPanel /> },
  ],
]

export function Settings({ tab }: { tab?: string | undefined }) {
  const hosts = useBoard((s) => s.hosts)
  const profiles = useBoard((s) => s.profiles)
  const shown: Record<SettingsTab, boolean> = {
    hosts: true,
    configs: configHosts(hosts).length > 0,
    profiles: true,
    assistant: profileNames(profiles).length > 0,
    tools: hosts.some((h) => canRunAgents(h)),
    plugins: true,
    notifications: true,
    shortcuts: true,
    voice: true,
    archived: profiles.length > 0,
    server: true,
    network: true,
    experiments: true,
  }
  const groups = TAB_GROUPS.map((group) => group.filter((t) => shown[t.id])).filter((group) => group.length > 0)
  const current = groups.flat().find((t) => t.id === tab) ?? groups[0]?.[0]
  if (!current) return null
  return (
    <SettingsShell
      header={<h1 className="text-[14px] font-semibold">Settings</h1>}
      navLabel="Settings"
      tabPrefix="settings"
      groups={groups}
      currentId={current.id}
      onSelect={(id) => navigate({ name: "settings", tab: id }, true)}
    >
      {current.panel()}
    </SettingsShell>
  )
}
