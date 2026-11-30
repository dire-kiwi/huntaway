//! Every fixture of tests/fixtures/types/ (values of every contract type and every method's payload and success,
//! sampled and encoded by the TypeScript contracts: scripts/fixtures.mjs) and tests/fixtures/demo/ (the TypeScript
//! server's real answers on a demo board: scripts/capture.mjs) decodes through its Rust type and encodes back to the
//! same bytes.

mod registry;

use std::path::Path;

fn lines(dir: &str) -> Vec<(String, String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(dir);
    let mut out = vec![];
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "tsv"))
        .collect();
    files.sort();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        for line in text.lines().filter(|l| !l.is_empty()) {
            let (ty, json) = line
                .split_once('\t')
                .unwrap_or_else(|| panic!("{name}: a line without a tab"));
            out.push((name.clone(), ty.to_owned(), json.to_owned()));
        }
    }
    out
}

/// Some text of `s` around byte `at`.
fn around(s: &str, at: usize) -> &str {
    let mut from = at.saturating_sub(60).min(s.len());
    while !s.is_char_boundary(from) {
        from -= 1;
    }
    let mut to = (at + 60).min(s.len());
    while !s.is_char_boundary(to) {
        to += 1;
    }
    &s[from..to]
}

fn check(dir: &str) -> usize {
    let all = lines(dir);
    let mut failures = vec![];
    for (file, ty, json) in &all {
        match registry::round_trip(ty, json) {
            None => failures.push(format!("{file}: no Rust type for {ty}")),
            Some(Err(e)) => failures.push(format!("{file}: {ty}: {e}\n    {json}")),
            Some(Ok(back)) if &back != json => {
                let at = back
                    .bytes()
                    .zip(json.bytes())
                    .position(|(a, b)| a != b)
                    .unwrap_or(back.len().min(json.len()));
                failures.push(format!(
                    "{file}: {ty}: differs at byte {at}\n    ts:   …{}\n    rust: …{}",
                    around(json, at),
                    around(&back, at)
                ));
            }
            Some(Ok(_)) => {}
        }
    }
    if !failures.is_empty() {
        panic!(
            "{} of {} fixtures don't round-trip:\n{}",
            failures.len(),
            all.len(),
            failures
                .iter()
                .take(std::env::var("GOLDEN_ALL").map_or(40, |_| usize::MAX))
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    all.len()
}

#[test]
fn every_sampled_value_round_trips() {
    assert!(check("tests/fixtures/types") > 1000);
}

#[test]
fn every_type_has_samples() {
    let have: std::collections::HashSet<String> = lines("tests/fixtures/types")
        .into_iter()
        .map(|(_, ty, _)| ty)
        .collect();
    let types: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/types.json")).unwrap();
    let missing: Vec<&str> = registry::NAMES
        .iter()
        .copied()
        .filter(|n| !have.contains(*n))
        .filter(|n| {
            // `()` payloads and successes have nothing to sample.
            !types
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == *n && t["void"] == true)
        })
        .collect();
    assert!(missing.is_empty(), "no fixture for: {missing:?}");
}

#[test]
fn the_demo_boards_answers_round_trip() {
    assert!(check("tests/fixtures/demo") > 10);
}
