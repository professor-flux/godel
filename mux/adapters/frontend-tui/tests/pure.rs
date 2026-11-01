//! The frontend's logic is pure: no file under `src/logic/` names a module that
//! makes effects or reads facts, and of crossterm it names only the key types.

use std::path::{Path, PathBuf};

/// Modules that do I/O, read a clock or the environment, or touch the terminal
/// or a socket, the clock types, and crossterm's reads and writes of the
/// terminal; `std::{` is banned too, since it would name any of them unseen.
const EFFECTS: [&str; 25] = [
    "std::io",
    "std::fs",
    "std::net",
    "std::time",
    "std::thread",
    "std::process",
    "std::env",
    "std::{",
    "Instant",
    "SystemTime",
    "tokio",
    "wire_rpc_socket",
    "crossterm::terminal",
    "event::read",
    "event::poll",
    "execute!",
    "queue!",
    ".exists(",
    ".canonicalize(",
    ".metadata(",
    ".read_dir(",
    "print!",
    "println!",
    "dbg!",
    "ratatui::init",
];

/// All the logic may take from crossterm: `crossterm::event::{…}` naming only
/// these, so a read or poll of the terminal cannot slip into the list.
const CROSSTERM: [&str; 4] = ["KeyCode", "KeyEvent", "KeyEventKind", "KeyModifiers"];

/// Each use of crossterm in `text`, outside a line comment, that names more
/// than [`CROSSTERM`].
fn crossterm_beyond_keys(text: &str) -> Vec<String> {
    let mut beyond = Vec::new();
    for line in text.lines() {
        let code = line.split("//").next().unwrap_or_default();
        for (at, _) in code.match_indices("crossterm") {
            let named = code[at..]
                .strip_prefix("crossterm::event::{")
                .and_then(|rest| rest.split_once('}'))
                .map(|(list, _)| list);
            let only_keys = named.is_some_and(|list| {
                list.split(',')
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .all(|name| CROSSTERM.contains(&name))
            });
            if !only_keys {
                beyond.push(line.trim().to_string());
            }
        }
    }
    beyond
}

/// Every file at or below `dir`.
fn files(dir: &Path) -> Vec<PathBuf> {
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
fn frontend_logic_has_no_effects() {
    let logic = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/logic");
    let files = files(&logic);
    assert!(files.len() >= 5, "the logic's files are found: {files:?}");
    for path in files {
        let text = std::fs::read_to_string(&path).expect("a source file");
        let found: Vec<_> = EFFECTS.iter().filter(|m| text.contains(**m)).collect();
        assert!(found.is_empty(), "{} names {found:?}", path.display());
        let beyond = crossterm_beyond_keys(&text);
        assert!(beyond.is_empty(), "{} takes {beyond:?}", path.display());
    }
}
