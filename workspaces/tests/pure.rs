//! A pure core: workspaces, and everything it pulls in, names no runtime,
//! socket, store or terminal crate, and its source makes no effect.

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

/// Every file under `dir`, however deep.
fn files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).expect("a directory is read") {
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
fn workspaces_core_is_pure() {
    let metadata = metadata();
    let core = closure(&metadata, "workspaces");
    let mut found: Vec<_> = IMPURE.iter().filter(|c| core.contains(**c)).collect();
    // The check sees what it must: the terminal adapter does pull in a
    // runtime.
    assert!(closure(&metadata, "workspaces-terminal-pty").contains("tokio"));

    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let named = effects_named(&manifest.join("src"));
    // The scan sees what it must: the terminal adapter does name a clock and
    // processes.
    let terminal = effects_named(&manifest.join("adapters/terminal-pty/src"));
    assert!(
        terminal
            .iter()
            .any(|(_, names)| names.contains(&"std::time") && names.contains(&"std::process")),
        "the scan missed the terminal adapter's effects: {terminal:?}"
    );
    found.sort();
    assert!(
        found.is_empty() && named.is_empty(),
        "workspaces pulls in {found:?}; the core's source names {named:#?}"
    );
}

/// Each file under `dir`, however deep, that names an effect, with the
/// effects it names.
fn effects_named(dir: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<&'static str>)> {
    let mut named = Vec::new();
    for path in files(dir) {
        let text = std::fs::read_to_string(&path).expect("a source file");
        let effects: Vec<_> = EFFECTS
            .iter()
            .copied()
            .filter(|m| text.contains(m))
            .collect();
        if !effects.is_empty() {
            named.push((path, effects));
        }
    }
    named
}

/// The quoted names in `text`'s list `const name`.
fn listed(text: &str, name: &str) -> Vec<String> {
    let start = text
        .find(&format!("const {name}:"))
        .unwrap_or_else(|| panic!("no list {name}"));
    let list = &text[start..];
    let list = &list[..list.find("];").expect("the list ends")];
    list.split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// No crate can name a test file of another, so this check keeps a copy of
/// wire's lists, which must stay equal to them.
#[test]
fn purity_lists_match_wire() {
    let ours = include_str!("pure.rs");
    let wire = include_str!("../../wire/tests/pure.rs");
    for name in ["IMPURE", "EFFECTS"] {
        assert!(!listed(ours, name).is_empty(), "{name} is read as empty");
        assert_eq!(
            listed(ours, name),
            listed(wire, name),
            "{name} is not wire's"
        );
    }
}
