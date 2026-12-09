//! What a host says of itself (packages/contracts/src/host.ts, update.ts): `public.health` and `GET /api/health`,
//! `host.info`, the hub's view of a host (`hub.hosts.watch`), and `admin.status`.

use serde::{Deserialize, Serialize};

/// The protocol this server speaks (contracts' `PROTOCOL`): changes only when RPC framing or an existing method's
/// meaning changes.
pub const PROTOCOL: i64 = 1;

/// The named capabilities of a board's own server (contracts' `Capability`; `About.ts`).
pub const CAPABILITIES: &[&str] = &["settings_sync", "mesh", "device_pairing", "images"];

/// `public.health`. `GET /api/health` gives the same fields, `name` third (the route writes the object as it was
/// built, not through the schema).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Health {
    pub ok: bool,
    pub host_id: String,
    pub version: String,
    pub protocol: i64,
    pub capabilities: Vec<String>,
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// `GET /api/health`'s body: `About.ts` builds the object with `name` after `host_id`, and the route writes it as
/// built.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HealthRoute<'a> {
    pub ok: bool,
    pub host_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<&'a str>,
    pub version: &'a str,
    pub protocol: i64,
    pub capabilities: &'a [String],
    pub commit: Option<&'a str>,
}

impl Health {
    pub fn route(&self) -> HealthRoute<'_> {
        HealthRoute {
            ok: self.ok,
            host_id: &self.host_id,
            name: self.name.as_deref(),
            version: &self.version,
            protocol: self.protocol,
            capabilities: &self.capabilities,
            commit: self.commit.as_deref(),
        }
    }
}

/// `rehearsal` of `HostInfo`: the board a read-only server is a copy of.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rehearsal {
    pub from: String,
    pub imported_at: String,
}

/// `host.info`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostInfo {
    pub host_id: String,
    pub host_name: String,
    pub build_id: String,
    pub version: String,
    pub protocol: i64,
    pub capabilities: Vec<String>,
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rehearsal: Option<Rehearsal>,
    pub commit: Option<String>,
    /// `checkout` or `releases`.
    pub updates_from: Option<String>,
    pub agents: bool,
    pub agent_clis: Vec<String>,
    /// `projects` or `access`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub data_dir: String,
    pub hostname: String,
    pub home: Option<String>,
}

/// A host as the hub shows it (contracts' `Host`): `hub.hosts.watch` gives the list, this host first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Host {
    pub id: String,
    pub name: String,
    pub local: bool,
    pub connected: bool,
    /// `local`, `outbound`, `inbound`, `ssh`, `reverse`, `hub` or `mesh`.
    pub mode: String,
    pub agents: Option<bool>,
    pub url: Option<String>,
    pub version: Option<String>,
    pub protocol: Option<i64>,
    pub capabilities: Vec<String>,
    pub commit: Option<String>,
    pub updates_from: Option<String>,
    pub last_seen: Option<String>,
    pub last_message_at: Option<String>,
    pub uplink: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_reason: Option<Option<String>>,
}

/// `admin.status` (contracts' `ServerStatus`), the fields this server fills.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerStatus {
    pub boot_id: String,
    pub started_at: String,
    pub version: String,
    pub updates_from: Option<String>,
    pub source_dir: Option<String>,
    pub running_commit: Option<String>,
    pub running_agents: i64,
    /// The restart job (contracts' `RestartJob`); this server has none.
    pub restart: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_commit: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_branch: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dirty: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_commits: Option<Vec<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn health() -> Health {
        Health {
            ok: true,
            host_id: "79e2".into(),
            version: "0.1.0".into(),
            protocol: PROTOCOL,
            capabilities: CAPABILITIES.iter().map(|s| s.to_string()).collect(),
            commit: Some("b24b".into()),
            name: Some("test".into()),
        }
    }

    #[test]
    fn health_in_the_schemas_order_and_the_routes() {
        // The TS server's `public.health` and `GET /api/health` (ids shortened).
        assert_eq!(
            serde_json::to_string(&health()).unwrap(),
            r#"{"ok":true,"host_id":"79e2","version":"0.1.0","protocol":1,"capabilities":["settings_sync","mesh","device_pairing","images"],"commit":"b24b","name":"test"}"#
        );
        assert_eq!(
            serde_json::to_string(&health().route()).unwrap(),
            r#"{"ok":true,"host_id":"79e2","name":"test","version":"0.1.0","protocol":1,"capabilities":["settings_sync","mesh","device_pairing","images"],"commit":"b24b"}"#
        );
    }
}
