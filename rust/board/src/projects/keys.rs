//! The server's side of project keys (apps/server/src/projects/keys.ts): the check that fails with the contract's
//! `Invalid`. The rules themselves are `huntaway-shared`'s (`keys.rs`).

use huntaway_protocol::errors::RpcError;
pub use huntaway_shared::keys::{
    KeyedProject, ProjectKeys, derive_key, former_keys_after, key_owner, new_project_key,
    normalize_key,
};
use huntaway_shared::keys::{ascii_lower, reserved};

fn fail(reason: impl Into<String>) -> RpcError {
    RpcError::invalid("key", reason)
}

/// A project's new key, checked: letters and digits, not a reserved key, and neither another of the profile's
/// projects' key nor one it had before (a project may take back its own).
pub fn check_key(
    projects: &[ProjectKeys],
    project_id: Option<&str>,
    key: &str,
) -> Result<String, RpcError> {
    if let Some(by) = reserved(key) {
        return Err(fail(format!("the key {key} is used by {by}; pick another")));
    }
    if key.is_empty() || key.chars().count() > 10 || !key.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return Err(fail("the key must be 1 to 10 letters or digits"));
    }
    let Some(other) = key_owner(projects, project_id, key) else {
        return Ok(key.to_owned());
    };
    if ascii_lower(&other.key) == ascii_lower(key) {
        return Err(fail(format!(
            "the project \"{}\" already has the key {key}",
            other.name
        )));
    }
    Err(fail(format!(
        "the key {key} was the project \"{}\"'s, and its old task keys still use it",
        other.name
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reason(r: Result<String, RpcError>) -> String {
        match r {
            Err(RpcError::Invalid { reason, .. }) => reason,
            other => format!("{other:?}"),
        }
    }

    fn p(id: &str, name: &str, key: &str, former: &[&str]) -> ProjectKeys {
        ProjectKeys {
            id: id.into(),
            name: name.into(),
            key: key.into(),
            former_keys: former.iter().map(|s| s.to_string()).collect(),
        }
    }

    // Projects.test.ts "project keys".
    #[test]
    fn are_derived_from_the_name() {
        let got: Vec<String> = ["omarchy sandbox", "Huntaway", "a b c d", "", "--", "x"]
            .iter()
            .map(|n| derive_key(n))
            .collect();
        assert_eq!(got, ["OS", "HUN", "ABC", "T", "T", "X"]);
    }

    #[test]
    fn are_the_projects_alone_former_keys_included() {
        let projects = [
            p("os", "omarchy-sandbox", "OMS", &["OS"]),
            p("web", "web", "WEB", &[]),
        ];
        assert_eq!(
            reason(check_key(&projects, Some("os"), "WEB")),
            "the project \"web\" already has the key WEB"
        );
        assert_eq!(
            reason(check_key(&projects, Some("os"), "O-S")),
            "the key must be 1 to 10 letters or digits"
        );
        assert_eq!(
            reason(check_key(&projects, Some("os"), "ABCDEFGHIJK")),
            "the key must be 1 to 10 letters or digits"
        );
        assert_eq!(
            reason(check_key(&projects, Some("web"), "os")),
            "the key os was the project \"omarchy-sandbox\"'s, and its old task keys still use it"
        );
        assert_eq!(
            reason(check_key(&projects, None, "A")),
            "the key A is used by the assistant; pick another"
        );
        assert_eq!(check_key(&projects, Some("os"), "OS").unwrap(), "OS");
        assert_eq!(new_project_key(&projects, "Oms"), "OMS2");
        assert_eq!(new_project_key(&projects, "G"), "GP");
        assert_eq!(
            former_keys_after("OMS", &["OS".into()], "OSX"),
            ["OS", "OMS"]
        );
        assert_eq!(
            former_keys_after("OSX", &["OS".into(), "OMS".into()], "OS"),
            ["OMS", "OSX"]
        );
    }
}
