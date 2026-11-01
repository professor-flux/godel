//! Types only: the bridge core, and everything it pulls in, names no runtime, socket,
//! store or terminal crate.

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
fn bridge_core_is_pure() {
    let metadata = metadata();
    let reached = closure(&metadata, "bridge");
    let found: Vec<_> = IMPURE.iter().filter(|c| reached.contains(**c)).collect();
    assert!(found.is_empty(), "bridge pulls in {found:?}");
    let allowed = ["wire", "serde", "serde_json", "schemars", "shell-words"];
    let direct: Vec<_> = metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["name"] == "bridge")
        .and_then(|p| p["dependencies"].as_array())
        .into_iter()
        .flatten()
        .filter(|d| d["kind"].is_null())
        .filter_map(|d| d["name"].as_str())
        .filter(|n| !allowed.contains(n))
        .collect();
    assert!(direct.is_empty(), "bridge depends directly on {direct:?}");

    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let files = files(&src);
    assert!(!files.is_empty(), "the core's files are found");
    for path in files {
        let text = std::fs::read_to_string(&path).expect("a source file");
        let found: Vec<_> = EFFECTS.iter().filter(|m| text.contains(**m)).collect();
        assert!(found.is_empty(), "{} names {found:?}", path.display());
    }
}

/// Every file at or below `dir`.
fn files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).expect("the dir is read") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.push(path);
        }
    }
    found
}

#[test]
fn the_check_sees_a_runtime() {
    // The check sees what it must: the socket adapter does pull in a runtime.
    assert!(closure(&metadata(), "bridge-topics-hub").contains("tokio"));
}

/// Modules that make effects or read facts: files, sockets, processes,
/// threads, clocks, the environment, the terminal; `std::{` is banned too,
/// since it would name any of them unseen.
const EFFECTS: [&str; 10] = [
    "std::fs",
    "std::net",
    "std::process",
    "std::thread",
    "std::time",
    "std::env",
    "std::io",
    "std::{",
    "SystemTime",
    "Instant",
];
