//! `godel --version` and `-V`, from the real binary.

#![allow(clippy::unwrap_used)]

use std::process::Command;

#[test]
fn version_names_the_release_and_its_commit() {
    let want = match option_env!("GODEL_COMMIT") {
        Some(commit) => format!("godel {} ({commit})\n", env!("CARGO_PKG_VERSION")),
        None => format!("godel {}\n", env!("CARGO_PKG_VERSION")),
    };
    for flag in ["--version", "-V"] {
        let out = Command::new(env!("CARGO_BIN_EXE_godel"))
            .arg(flag)
            .env("HOME", "/nonexistent")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{flag}");
        assert_eq!(String::from_utf8(out.stdout).unwrap(), want, "{flag}");
    }
}

#[test]
fn a_build_from_git_knows_its_commit() {
    // This repository is a git checkout, so its own build carries the commit.
    let commit = env!("GODEL_COMMIT");
    assert!(
        commit.len() >= 7 && commit.chars().all(|c| c.is_ascii_hexdigit()),
        "{commit}"
    );
}
