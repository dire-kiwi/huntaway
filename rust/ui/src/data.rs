//! What the board is drawn from when no server is followed: a fixture of `board.watch`'s snapshot and `plugins.list`
//! (fixtures/demo-board.json, captured from `scripts/test-server.sh --demo`), turned into huntaway-client's merged
//! [`Board`] as a live board is, so the views read one thing either way.

use huntaway_client::board::{Board, HostBoard, HostPart, apply_board_event, merge_boards};
use huntaway_client::session::{SessionState, SessionView};
use serde::Deserialize;
use serde_json::{Value, json};

/// A plugin the sidebar lists a page of (`plugins.list`'s fields it reads).
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub nav: Option<PluginNav>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct PluginNav {
    pub title: String,
}

/// A fixture: the snapshot `board.watch` sends first, and the plugins.
#[derive(Clone, Debug)]
pub struct Fixture {
    pub board: Board,
    pub plugins: Vec<Plugin>,
}

/// The host id a fixture's board is on.
pub const FIXTURE_HOST: &str = "fixture";

pub use crate::model::parse_time;

impl Fixture {
    pub fn parse(json: &str) -> anyhow::Result<Self> {
        let v: Value = serde_json::from_str(json)?;
        Ok(Fixture {
            board: board_of(&v["snapshot"], FIXTURE_HOST),
            plugins: serde_json::from_value(v.get("plugins").cloned().unwrap_or(json!([])))?,
        })
    }
}

/// A snapshot as one live host's merged board.
pub fn board_of(snapshot: &Value, host_id: &str) -> Board {
    let mut host = HostBoard::empty(host_id);
    for m in [
        json!({"type": "hello", "host_id": host_id, "boot": "fixture", "seq": 0}),
        snapshot.clone(),
    ] {
        match apply_board_event(&host, &m) {
            Ok(Some(next)) => host = next,
            Ok(None) => {}
            Err(e) => log::warn!("the fixture's board doesn't read: {e}"),
        }
    }
    let part = HostPart {
        host_id: host_id.into(),
        session: SessionView {
            state: SessionState::Live,
            info: None,
        },
        board: Some(host),
        entry: None,
    };
    merge_boards(&Board::default(), &[part], Some(host_id), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_demo_fixture() {
        let fixture = Fixture::parse(crate::DEMO_FIXTURE).unwrap();
        let board = &fixture.board;
        assert!(board.loaded && board.connected);
        assert_eq!(board.profiles[0].name, "Default");
        assert_eq!(board.tasks.len(), 12);
        assert!(fixture.plugins.iter().any(|p| p.id == "docs"));
    }
}
