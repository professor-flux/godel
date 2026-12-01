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
fn a_git_build_carries_its_commit() {
    // CI builds from a git checkout of godel and says so, so a build that
    // lost its commit there fails rather than printing the release alone.
    if std::env::var("GODEL_EXPECT_COMMIT").as_deref() == Ok("1") {
        assert!(
            option_env!("GODEL_COMMIT").is_some(),
            "built from a git checkout of godel, yet no GODEL_COMMIT"
        );
    }
}

#[test]
fn a_commit_is_a_short_hash() {
    // Built from a git checkout of godel, the build carries its commit;
    // built from a source archive, it carries none.
    if let Some(commit) = option_env!("GODEL_COMMIT") {
        assert!(
            commit.len() >= 7 && commit.chars().all(|c| c.is_ascii_hexdigit()),
            "{commit}"
        );
    }
}
