//! The inbox core, and everything it pulls in, names no runtime, socket,
//! store or terminal crate, and its source names no I/O, clock, thread or
//! process module.

use std::collections::{HashMap, HashSet};
use std::process::Command;

use serde_json::Value;

/// Crates that do I/O a core may not: runtimes, sockets, stores, terminals.
const IMPURE: [&str; 15] = [
    "tokio",
    "mio",
    "socket2",
    "async-std",
    "smol",
    "hyper",
    "reqwest",
    "ureq",
    "rusqlite",
    "libsqlite3-sys",
    "pty-process",
    "nix",
    "crossterm",
    "termion",
    "vt100",
];

/// The names of every crate `root` pulls in as a normal dependency.
fn closure(metadata: &Value, root: &str) -> HashSet<String> {
    let names: HashMap<&str, &str> = metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| Some((p["id"].as_str()?, p["name"].as_str()?)))
        .collect();
    let nodes: HashMap<&str, &Value> = metadata["resolve"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| Some((n["id"].as_str()?, n)))
        .collect();
    let start = names
        .iter()
        .find(|(_, name)| **name == root)
        .map(|(id, _)| *id)
        .expect("the crate is in the workspace");
    let mut seen = HashSet::new();
    let mut todo = vec![start];
    while let Some(id) = todo.pop() {
        if !seen.insert(id) {
            continue;
        }
        for dep in nodes[id]["deps"].as_array().into_iter().flatten() {
            let normal = dep["dep_kinds"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|k| k["kind"].is_null());
            if normal && let Some(pkg) = dep["pkg"].as_str() {
                todo.push(pkg);
            }
        }
    }
    seen.into_iter().map(|id| names[id].to_owned()).collect()
}

fn metadata() -> Value {
    let out = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--offline",
            "--manifest-path",
        ])
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"))
        .output()
        .expect("cargo runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("metadata is JSON")
}

#[test]
fn inbox_core_is_pure() {
    let metadata = metadata();
    let inbox = closure(&metadata, "inbox");
    let found: Vec<_> = IMPURE.iter().filter(|c| inbox.contains(**c)).collect();
    assert!(found.is_empty(), "inbox pulls in {found:?}");
    // The check sees what it must: the hub's store adapter does pull in a store.
    assert!(closure(&metadata, "hub-datastore-sqlite").contains("rusqlite"));

    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let found = effects_named(&manifest.join("src"));
    assert!(found.is_empty(), "the core's source names {found:?}");
    // The scan sees what it must: the hub's clock adapter does name the clock.
    let clock = effects_named(&manifest.join("../hub/adapters/clock-system/src"));
    assert!(
        clock.iter().any(|(_, names)| names.contains(&"SystemTime")),
        "the scan missed the clock adapter's clock: {clock:?}"
    );
}

/// Each file under `dir`, at any depth, with the effect modules it names.
fn effects_named(dir: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<&'static str>)> {
    let mut found = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for entry in std::fs::read_dir(&dir).expect("a directory is read") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                todo.push(path);
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("a source file");
            let names: Vec<_> = EFFECTS.into_iter().filter(|m| text.contains(m)).collect();
            if !names.is_empty() {
                found.push((path, names));
            }
        }
    }
    found
}

/// Modules that make effects or read facts: files, sockets, processes,
/// threads, clocks, the environment, the terminal.
const EFFECTS: [&str; 9] = [
    "std::fs",
    "std::net",
    "std::process",
    "std::thread",
    "std::time",
    "std::env",
    "std::io",
    "SystemTime",
    "Instant",
];
