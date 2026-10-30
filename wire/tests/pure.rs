//! Types only: wire, and everything it pulls in, names no runtime, socket,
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
fn wire_core_is_pure() {
    let metadata = metadata();
    let wire = closure(&metadata, "wire");
    let found: Vec<_> = IMPURE.iter().filter(|c| wire.contains(**c)).collect();
    assert!(found.is_empty(), "wire pulls in {found:?}");
    // The check sees what it must: the socket adapter does pull in a runtime.
    assert!(closure(&metadata, "wire-rpc-socket").contains("tokio"));

    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for file in std::fs::read_dir(&src).expect("src is read") {
        let path = file.expect("an entry").path();
        let text = std::fs::read_to_string(&path).expect("a source file");
        let found: Vec<_> = EFFECTS.iter().filter(|m| text.contains(**m)).collect();
        assert!(found.is_empty(), "{} names {found:?}", path.display());
    }
}

/// Modules that make effects or read facts: files, sockets, processes,
/// threads, clocks, the environment, the terminal.
const EFFECTS: [&str; 10] = [
    "std::fs",
    "std::net",
    "std::process",
    "std::thread",
    "std::time",
    "std::env",
    "std::io::stdin",
    "std::io::stdout",
    "SystemTime",
    "Instant",
];
