//! Every operator the interface asks for by name exists.
//!
//! An id is a string, so nothing at compile time says that a button names an
//! operator that was renamed or never written: the button does nothing, and
//! only the status bar says why. Three releases in a row fixed one of these.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// What an id is written directly after, where it is one to run.
const CALLS: [&str; 7] = [
    "run(",
    "run_op(",
    "run_op_with(",
    "dispatch(",
    "Action::new(",
    "send_edit(state, ",
    "Run::Dispatch(",
];

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The string literals of `source`, each with where it starts and ends.
fn ids(source: &str) -> Vec<(usize, usize, &str)> {
    let is_id = |s: &str| {
        s.split_once('.').is_some_and(|(space, name)| {
            let word = |w: &str| {
                !w.is_empty()
                    && w.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            };
            word(space) && word(name)
        })
    };
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(open) = source[at..].find('"').map(|i| at + i) {
        let Some(close) = source[open + 1..].find('"').map(|i| open + 1 + i) else {
            break;
        };
        let text = &source[open + 1..close];
        // A closing quote taken for an opening one gives no id, and the scan
        // goes on from it: it cannot fall out of step.
        if is_id(text) {
            found.push((open, close + 1, text));
            at = close + 1;
        } else {
            at = open + 1;
        }
    }
    found
}

#[test]
fn every_operator_the_interface_names_exists() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    sources(&here.join("src"), &mut files);
    sources(&here.join("../../crates/kreate-ui/src"), &mut files);
    sources(&here.join("../../crates/kreate-input/src"), &mut files);

    let mut registry = kreate_ops::OperatorRegistry::new();
    kreate_ops::ops::register_builtin(&mut registry);
    // What the application does itself, by its arms: `"view.pan" =>`.
    let app = std::fs::read_to_string(here.join("src/main.rs")).unwrap();
    let own: BTreeSet<&str> = ids(&app)
        .into_iter()
        .filter(|(_, end, _)| {
            let after = app[*end..].trim_start();
            ["=>", "|", "if "].iter().any(|p| after.starts_with(p))
        })
        .map(|(_, _, id)| id)
        .collect();

    let (mut asked, mut missing) = (0, Vec::new());
    for file in &files {
        let source = std::fs::read_to_string(file).unwrap();
        // Its tests come last, and name what they like.
        let shipped = source.find("\n#[cfg(test)]").unwrap_or(source.len());
        let source = &source[..shipped];
        for (start, _, id) in ids(source) {
            let before = source[..start].trim_end();
            if !CALLS.iter().any(|c| before.ends_with(c.trim_end())) {
                continue;
            }
            asked += 1;
            if registry.get(id).is_none() && !own.contains(id) {
                let line = source[..start].matches('\n').count() + 1;
                missing.push(format!("{}:{line}: {id}", file.display()));
            }
        }
    }
    // The scan itself still finds what it is for.
    assert!(asked > 300, "only {asked} ids were found");
    assert!(
        missing.is_empty(),
        "no such operator:\n{}",
        missing.join("\n")
    );
}
