//! Sets `GODEL_COMMIT` to the short commit this binary is built from, when it
//! is built from a git checkout of godel itself; `godel --version` prints it.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Source unpacked inside some other repository is not built from git:
    // that repository's commit says nothing of this source.
    if !in_own_checkout() {
        return;
    }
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

/// Whether git's top folder here is this workspace's root, the package
/// folder's parent.
fn in_own_checkout() -> bool {
    let Some(package) = std::env::var_os("CARGO_MANIFEST_DIR") else {
        return false;
    };
    let Some(root) = Path::new(&package).parent() else {
        return false;
    };
    let Some(top) = git(&["rev-parse", "--show-toplevel"]) else {
        return false;
    };
    match (root.canonicalize(), Path::new(&top).canonicalize()) {
        (Ok(root), Ok(top)) => root == top,
        _ => false,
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
