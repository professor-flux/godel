//! The release workflow's own steps that tests can hold: the installer it
//! stamps and sums, and the notes it writes, from `scripts/release-notes.sh`
//! run against a throwaway repository.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn workflow() -> String {
    std::fs::read_to_string(root().join(".github/workflows/release.yml")).unwrap()
}

/// The line of the workflow that holds `needle`, trimmed.
fn line_of<'a>(workflow: &'a str, needle: &str) -> Option<(usize, &'a str)> {
    workflow
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains(needle))
        .map(|(at, line)| (at, line.trim()))
}

#[test]
fn the_release_stamps_its_installer_and_sums_it() {
    let workflow = workflow();
    // The installer the release serves is the stamped copy, in `dist`, which
    // the release uploads whole.
    let (stamped, _) = line_of(
        &workflow,
        r#"run: scripts/stamp-install.sh "$TAG" dist/install.sh"#,
    )
    .expect("a step stamps dist/install.sh with the tag");
    // Its line is in SHA256SUMS, written after the stamp, from `dist`.
    let (summed, line) = line_of(&workflow, "> SHA256SUMS").expect("a step writes SHA256SUMS");
    assert_eq!(line, "sha256sum godel-*.tar.gz install.sh > SHA256SUMS");
    assert!(
        stamped < summed,
        "the sums are taken before the stamp takes"
    );
    let (_, uploaded) = line_of(&workflow, "--notes-file notes.md").unwrap();
    assert!(uploaded.ends_with(" dist/*"), "{uploaded}");
}

#[test]
fn the_release_notes_come_from_the_notes_script() {
    let workflow = workflow();
    let (_, line) = line_of(&workflow, "scripts/release-notes.sh")
        .expect("a step writes the notes with the notes script");
    assert_eq!(line, r#"scripts/release-notes.sh "$TAG" > notes.md"#);
    // And nothing else finds the tag before.
    assert!(!workflow.contains("git describe"), "{workflow}");
}

/// A throwaway repository, its commits and tags made by `git` with no
/// config of the user's.
struct Repo {
    dir: tempfile::TempDir,
}

impl Repo {
    fn new() -> Repo {
        let repo = Repo {
            dir: tempfile::tempdir().unwrap(),
        };
        repo.git(&["init", "-q", "-b", "main"]);
        repo
    }

    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        // A git hook, as pre-push running check.sh, exports GIT_DIR and its
        // kin; inherited, they would point these calls at the real repo.
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(&name);
            }
        }
        command
            .current_dir(self.dir.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "a")
            .env("GIT_AUTHOR_EMAIL", "a@example.com")
            .env("GIT_COMMITTER_NAME", "a")
            .env("GIT_COMMITTER_EMAIL", "a@example.com");
        command
    }

    fn git(&self, args: &[&str]) {
        let status = self.command(Path::new("git")).args(args).status().unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// A commit with this subject, tagged with each of `tags`.
    fn commit(&self, subject: &str, tags: &[&str]) {
        self.git(&["commit", "-q", "--allow-empty", "-m", subject]);
        for tag in tags {
            self.git(&["tag", tag]);
        }
    }

    /// The notes of the release `tag`.
    fn notes(&self, tag: &str) -> String {
        let out = self
            .command(Path::new("/bin/sh"))
            .arg(root().join("scripts/release-notes.sh"))
            .arg(tag)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
}

#[test]
fn a_releases_notes_run_from_the_last_release_and_a_candidates_from_any_tag() {
    let repo = Repo::new();
    repo.commit("start", &["v0.1.0"]);
    repo.commit("a feature", &[]);
    repo.commit("bump to 0.2.0", &["v0.2.0-rc.1"]);
    repo.commit("a fix", &["v0.2.0-rc.2", "v0.2.0"]);
    // The first release has no tag before it.
    let first = repo.notes("v0.1.0");
    assert!(first.starts_with("First release.\n"), "{first}");
    assert!(
        first.contains(
            "curl -fsSL https://github.com/professor-flux/godel/releases/latest/download/install.sh | sh"
        ),
        "{first}"
    );
    // A candidate's run from the tag before it, of any kind.
    assert_eq!(repo.notes("v0.2.0-rc.1"), "- bump to 0.2.0\n- a feature\n");
    assert_eq!(repo.notes("v0.2.0-rc.2"), "- a fix\n");
    // A release's from the release before it, past its candidates.
    assert_eq!(
        repo.notes("v0.2.0"),
        "- a fix\n- bump to 0.2.0\n- a feature\n"
    );
}

#[test]
fn a_first_release_after_candidates_is_a_first_release() {
    let repo = Repo::new();
    repo.commit("start", &["v0.1.0-rc.1"]);
    repo.commit("a fix", &["v0.1.0"]);
    assert_eq!(
        repo.notes("v0.1.0-rc.1").lines().next(),
        Some("First release.")
    );
    assert_eq!(repo.notes("v0.1.0").lines().next(), Some("First release."));
}
