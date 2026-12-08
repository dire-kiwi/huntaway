//! Small files of the data folder: `import.json` (apps/server/src/platform/ImportRecord.ts) and `app/state.json`
//! (apps/server/src/update/releases/{installed,appDir}.ts, shared with the desktop app).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{DataDir, read_text, write_private};
use crate::{Error, Result};

/// `import.json`: what `huntaway import-legacy` leaves in the folder it filled, read by every start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportRecord {
    /// The old data folder.
    pub from: String,
    pub at: String,
    /// Null in a rehearsal, which keeps no identity of the old host's.
    pub old_host_id: Option<String>,
    /// Only a read-only server opens a rehearsal.
    pub rehearsal: bool,
    /// The old database file the import read, under `from`.
    pub database: String,
}

pub const IMPORT_FILE: &str = "import.json";

/// The folder's `import.json`, if it has one. One that doesn't read fails the start, as in the TypeScript.
pub fn import_record(data: &DataDir) -> Result<Option<ImportRecord>> {
    let file = data.file(IMPORT_FILE);
    if !file.exists() {
        return Ok(None);
    }
    let bytes = std::fs::read(&file)?;
    crate::json_text::from_str(&crate::json_text::text_of(&bytes))
        .map(Some)
        .map_err(|e| Error::Startup(format!("{} doesn't read: {e}", file.display())))
}

/// Writes `import.json` as the importer does: compact JSON and a newline, 0600.
pub fn write_import_record(data: &DataDir, record: &ImportRecord) -> Result<()> {
    let text = format!("{}\n", serde_json::to_string(record)?);
    write_private(&data.file(IMPORT_FILE), text.as_bytes(), 0o600)?;
    Ok(())
}

/// `app/state.json`: which downloaded release is current, and the rest of the staging.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Installed {
    pub current: Option<String>,
    pub previous: Option<String>,
    pub staged: Option<String>,
    pub trying: Option<String>,
    pub bad: Vec<String>,
    /// Keys the desktop app or a newer server wrote, kept as they are.
    pub other: Map<String, Value>,
}

const KNOWN: &[&str] = &["current", "previous", "staged", "trying", "bad"];

/// `app/state.json`, or the empty state if it isn't there or doesn't read (logged, as the TypeScript does). An odd value
/// of a known key reads as none.
pub fn installed(data: &DataDir) -> Installed {
    let file = data.app().join("state.json");
    let Some(text) = read_text(&file) else {
        return Installed::default();
    };
    let record: Map<String, Value> = match crate::json_text::from_str(&text) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("ignoring {}: {e}", file.display());
            return Installed::default();
        }
    };
    let str_of = |k: &str| record.get(k).and_then(Value::as_str).map(str::to_owned);
    Installed {
        current: str_of("current"),
        previous: str_of("previous"),
        staged: str_of("staged"),
        trying: str_of("trying"),
        bad: record
            .get("bad")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        other: record
            .into_iter()
            .filter(|(k, _)| !KNOWN.contains(&k.as_str()))
            .collect(),
    }
}

/// The file's text: the known keys first, then the others by name, compact, and a newline (`toRecord`).
pub fn installed_text(s: &Installed) -> String {
    let mut out = Map::new();
    out.insert("current".into(), s.current.clone().into());
    out.insert("previous".into(), s.previous.clone().into());
    out.insert("staged".into(), s.staged.clone().into());
    out.insert("trying".into(), s.trying.clone().into());
    out.insert("bad".into(), s.bad.clone().into());
    let mut others: Vec<(&String, &Value)> = s.other.iter().collect();
    others.sort_by(|a, b| a.0.cmp(b.0));
    for (k, v) in others {
        out.insert(k.clone(), v.clone());
    }
    format!("{}\n", Value::Object(out))
}

/// Writes `app/state.json` through `state.json.<pid>.tmp` and a rename, so the desktop app never reads half of it.
pub fn write_installed(data: &DataDir, s: &Installed) -> Result<()> {
    let app = data.app();
    std::fs::create_dir_all(&app)?;
    let tmp = app.join(format!("state.json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, installed_text(s))?;
    if let Err(e) = std::fs::rename(&tmp, app.join("state.json")) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_record_is_compact_with_a_newline() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::at(dir.path());
        assert!(import_record(&data).unwrap().is_none());
        let record = ImportRecord {
            from: "/old".into(),
            at: "2026-11-29T09:28:45.974Z".into(),
            old_host_id: None,
            rehearsal: true,
            database: "huntaway-2.db".into(),
        };
        write_import_record(&data, &record).unwrap();
        assert_eq!(
            std::fs::read_to_string(data.file("import.json")).unwrap(),
            "{\"from\":\"/old\",\"at\":\"2026-11-29T09:28:45.974Z\",\"old_host_id\":null,\"rehearsal\":true,\"database\":\"huntaway-2.db\"}\n"
        );
        assert_eq!(import_record(&data).unwrap().unwrap(), record);
        std::fs::write(data.file("import.json"), "{}").unwrap();
        assert!(import_record(&data).is_err());
    }

    #[test]
    fn app_state_keeps_other_keys_sorted_after_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::at(dir.path());
        std::fs::create_dir_all(data.app()).unwrap();
        std::fs::write(
            data.app().join("state.json"),
            r#"{"zeta":1,"current":"1.0.0","bad":["0.9",3],"alpha":{"x":true},"trying":5}"#,
        )
        .unwrap();
        let s = installed(&data);
        assert_eq!(s.current.as_deref(), Some("1.0.0"));
        assert_eq!(s.trying, None);
        assert_eq!(s.bad, ["0.9"]);
        write_installed(&data, &s).unwrap();
        assert_eq!(
            std::fs::read_to_string(data.app().join("state.json")).unwrap(),
            "{\"current\":\"1.0.0\",\"previous\":null,\"staged\":null,\"trying\":null,\"bad\":[\"0.9\"],\"alpha\":{\"x\":true},\"zeta\":1}\n"
        );
    }
}
