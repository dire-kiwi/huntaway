import { useBoard } from "../../state/board"
import { defaultAgentHost } from "../boardHelpers"
import { ProfileForm } from "./hosts/ProfileForm"
import { HostsPanel } from "./panels"

export function Onboarding() {
  const host = useBoard((s) => defaultAgentHost(s.hosts))
  return (
    <div className={`flex h-full overflow-y-auto p-6 ${host ? "" : "items-center justify-center"}`}>
      <div className={`w-full rounded-2xl border border-line bg-panel p-6 ${host ? "m-auto max-w-md" : "max-w-2xl"}`}>
        <h1 className="mb-1 text-[16px] font-semibold">Welcome to Huntaway</h1>
        {host ? (
          <>
            <p className="mb-5 text-[13px] text-muted">
              Create a profile to get started. Its agents use a Claude config directory, e.g. <code>~/.claude-work</code> or <code>~/.claude-personal</code>;
              more (including Codex and ACP agent ones, such as Google's Antigravity) can be added under Settings → Agent configs.
            </p>
            <ProfileForm hostId={host} onDone={() => {}} />
          </>
        ) : (
          <>
            <p className="mb-5 text-[13px] text-muted">
              This board doesn&apos;t run agents itself. Connect a machine that can, for example your workstation over SSH, then create a profile on it.
            </p>
            <HostsPanel />
          </>
        )}
      </div>
    </div>
  )
}
