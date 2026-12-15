//! Every sheet must lay out, route and draw matching its snapshot under
//! ``tests/snapshots``: placement, routes, warnings and drawing segments
//! (floats to 1e-6).
//!
//! ``PFD_CASE=<substring>`` runs only the matching sheets.

mod common;

use std::path::{Path, PathBuf};

use common::{diff, json_files, repo};
use pfd::{Flowsheet, render};
use serde_json::Value;

fn check(spec: &Path, snap: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(spec).unwrap();
    let fs = Flowsheet::from_json(&text).map_err(|e| format!("read: {e}"))?;
    let d = fs.build(4, true).map_err(|e| format!("build: {e}"))?;
    let got = render::snapshot(&d).map_err(|e| format!("draw: {e}"))?;
    if std::env::var("PFD_UPDATE_SNAPSHOTS").ok().as_deref() == Some("1") {
        if let Some(parent) = snap.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(snap, serde_json::to_string_pretty(&got).unwrap() + "\n").unwrap();
        return Ok(());
    }
    let want: Value = serde_json::from_str(&std::fs::read_to_string(snap).unwrap()).unwrap();
    for key in ["placed", "routes", "warnings", "drawing"] {
        if let Some(d) = diff(&got[key], &want[key], key) {
            return Err(d);
        }
    }
    Ok(())
}

fn run(pairs: Vec<(PathBuf, PathBuf)>) {
    let only = std::env::var("PFD_CASE").ok();
    let mut failed = Vec::new();
    let mut count = 0;
    for (spec, snap) in pairs {
        let name = spec.strip_prefix(repo()).unwrap().display().to_string();
        if only.as_ref().is_some_and(|o| !name.contains(o.as_str())) {
            continue;
        }
        count += 1;
        let start = std::time::Instant::now();
        let result = check(&spec, &snap);
        let ms = start.elapsed().as_millis();
        match result {
            Ok(()) => eprintln!("ok   {name} ({ms} ms)"),
            Err(e) => {
                eprintln!("FAIL {name} ({ms} ms): {e}");
                failed.push(name);
            }
        }
    }
    assert!(
        failed.is_empty(),
        "{} of {count} sheets differ: {failed:?}",
        failed.len()
    );
}

#[test]
fn cases_match_the_python_snapshots() {
    let root = repo().join("tests/cases");
    let mut files = Vec::new();
    json_files(&root, &mut files);
    let pairs = files
        .into_iter()
        .filter(|p| !p.starts_with(root.join("invalid")))
        .map(|p| {
            let rel = p.strip_prefix(&root).unwrap().to_path_buf();
            (p, repo().join("tests/snapshots/cases").join(rel))
        })
        .collect();
    run(pairs);
}

#[test]
fn examples_match_the_python_snapshots() {
    let root = repo().join("examples");
    let mut files = Vec::new();
    json_files(&root, &mut files);
    let pairs = files
        .into_iter()
        .map(|p| {
            let name = p.file_name().unwrap().to_owned();
            (p, repo().join("tests/snapshots").join(name))
        })
        .collect();
    run(pairs);
}
