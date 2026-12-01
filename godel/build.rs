//! Sets `GODEL_COMMIT` to the short commit this binary is built from, when it
//! is built from a git checkout; `godel --version` prints it.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let Some(commit) = git(&["rev-parse", "--short", "HEAD"]) else {
        return;
    };
    println!("cargo:rustc-env=GODEL_COMMIT={commit}");
    // A commit or a checkout writes HEAD or the branch it names, and logs
    // either in HEAD's reflog.
    for file in ["HEAD", "logs/HEAD", "packed-refs"] {
        if let Some(path) = git(&["rev-parse", "--git-path", file]) {
            rerun_if_changed(path);
        }
    }
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"])
        && let Some(file) = git(&["rev-parse", "--git-path", &branch])
    {
        rerun_if_changed(file);
    }
}

/// What `git args` prints, trimmed, if it succeeds and prints anything.
fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    let said = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !said.is_empty()).then_some(said)
}

/// Reruns this script when `path` changes; git prints it relative to the
/// package folder, where this script runs.
fn rerun_if_changed(path: String) {
    let path = PathBuf::from(path);
    if path.exists() {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}
