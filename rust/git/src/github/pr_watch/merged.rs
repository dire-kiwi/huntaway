//! Reading many pull requests' states in one GraphQL query (apps/server/src/github/prWatch/merged.ts), for the watcher
//! that notices pull requests merged or closed on GitHub. Plain functions.

use serde_json::Value;

use super::pr::{Check, Step, at, checks_of, checks_query, errors_of, obj, obj_or_null};
use super::target::Target;

/// The most pull requests one query reads.
pub const CHUNK: usize = 50;

/// A query's string variables (`-f`) and number variables (`-F`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub query: String,
    pub vars: Vec<(String, String)>,
    pub numbers: Vec<(String, i64)>,
}

/// The query that reads `targets`' states, aliased `pr0`, `pr1`… with their variables.
pub fn states_query(targets: &[Target]) -> Query {
    let mut params = Vec::new();
    let mut fields = String::new();
    let mut vars = Vec::new();
    let mut numbers = Vec::new();
    for (i, t) in targets.iter().enumerate() {
        params.push(format!("$o{i}: String!, $n{i}: String!, $p{i}: Int!"));
        let checks = checks_query().replace("$number", &format!("$p{i}"));
        fields.push_str(&format!(
            "  pr{i}: repository(owner: $o{i}, name: $n{i}) {{ pullRequest(number: $p{i}) {{ state {checks} }} }}\n"
        ));
        vars.push((format!("o{i}"), t.owner.clone()));
        vars.push((format!("n{i}"), t.name.clone()));
        numbers.push((format!("p{i}"), t.number));
    }
    Query {
        query: format!("query({}) {{\n{fields}}}", params.join(", ")),
        vars,
        numbers,
    }
}

/// A pull request as the states query found it.
#[derive(Debug, Clone, PartialEq)]
pub struct StateRead {
    /// `open`, `merged` or `closed`.
    pub state: String,
    /// Its head commit, and that commit's checks.
    pub head: String,
    pub checks: Vec<Check>,
}

/// The pull requests in an answer to [`states_query`] for `n` of them: None for one GitHub didn't return. None at all
/// fails with GitHub's errors.
pub fn states_of(v: &Value, n: usize) -> Result<Vec<Option<StateRead>>, String> {
    let Some(data) = obj_or_null(obj(Some(v)).get("data")) else {
        return Err(errors_of(Some(v), "GitHub didn't return the pull requests"));
    };
    let data = Value::Object(data.clone());
    Ok((0..n)
        .map(|i| {
            let key = format!("pr{i}");
            let pr = at(Some(&data), &[Step::Key(&key), Step::Key("pullRequest")]);
            let state = obj(pr).get("state")?.as_str()?;
            Some(StateRead {
                state: state.to_lowercase(),
                head: obj(pr)
                    .get("headRefOid")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                checks: checks_of(pr),
            })
        })
        .collect())
}
