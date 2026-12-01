//! `install.sh`, the repository's installer, run against fake release folders
//! read as `file://` URLs, with the platform faked by a `uname` first on
//! `PATH`.

#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const TARGETS: [&str; 4] = [
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
];

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../install.sh")
}

/// A throwaway place: a release site, a home, and the stubs' folder.
struct Site {
    dir: tempfile::TempDir,
}

impl Site {
    fn new() -> Site {
        let site = Site {
            dir: tempfile::tempdir().unwrap(),
        };
        for folder in ["site", "home", "stubs"] {
            std::fs::create_dir(site.dir.path().join(folder)).unwrap();
        }
        site
    }

    fn path(&self, rest: &str) -> PathBuf {
        self.dir.path().join(rest)
    }

    /// A release of `version` in `folder` of the site, an archive per
    /// target whose `godel` prints its version and target.
    fn release(&self, folder: &str, version: &str) -> PathBuf {
        let at = self.path("site").join(folder);
        std::fs::create_dir_all(&at).unwrap();
        for target in TARGETS {
            let pack = self.path(&format!("pack-{version}-{target}"));
            std::fs::create_dir(&pack).unwrap();
            executable(
                &pack.join("godel"),
                &format!("#!/bin/sh\necho \"godel {version} {target}\"\n"),
            );
            std::fs::write(pack.join("LICENSE"), "the licence\n").unwrap();
            let archive = at.join(format!("godel-{version}-{target}.tar.gz"));
            let packed = Command::new("tar")
                .arg("-czf")
                .arg(&archive)
                .arg("-C")
                .arg(&pack)
                .args(["godel", "LICENSE"])
                .status()
                .unwrap();
            assert!(packed.success());
        }
        let sums = Command::new("sh")
            .arg("-c")
            .arg("(sha256sum godel-*.tar.gz 2>/dev/null || shasum -a 256 godel-*.tar.gz) > SHA256SUMS")
            .current_dir(&at)
            .status()
            .unwrap();
        assert!(sums.success());
        at
    }

    /// Makes this the platform `uname` reports, and `sysctl` say whether
    /// the shell runs translated by Rosetta.
    fn platform(&self, os: &str, arch: &str, translated: bool) {
        let stubs = self.path("stubs");
        executable(
            &stubs.join("uname"),
            &format!("#!/bin/sh\ncase \"$1\" in -m) echo {arch} ;; *) echo {os} ;; esac\n"),
        );
        executable(
            &stubs.join("sysctl"),
            &format!("#!/bin/sh\necho {}\n", u8::from(translated)),
        );
    }

    /// Runs the installer with `vars`, with the stubs and the system's own
    /// folders as `PATH` unless `vars` gives one.
    fn install(&self, vars: &[(&str, &str)]) -> Output {
        let mut command = Command::new("/bin/sh");
        command
            .arg(script())
            .env_clear()
            .env("HOME", self.path("home"))
            .env("PATH", self.search_path(&[]))
            .env(
                "GODEL_DOWNLOAD_URL",
                format!("file://{}", self.path("site").display()),
            );
        for (name, value) in vars {
            command.env(name, value);
        }
        command.output().unwrap()
    }

    /// The stubs, then `first`, then the system's own folders.
    fn search_path(&self, first: &[&Path]) -> String {
        let mut folders = vec![self.path("stubs")];
        folders.extend(first.iter().map(|folder| folder.to_path_buf()));
        folders.extend(["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from));
        std::env::join_paths(folders)
            .unwrap()
            .into_string()
            .unwrap()
    }

    fn default_dir(&self) -> PathBuf {
        self.path("home/.local/bin")
    }
}

fn executable(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// What the installed `godel` prints when run.
fn ran(godel: &Path) -> String {
    let out = Command::new(godel).output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn each_platform_gets_its_own_archive() {
    for (os, arch, translated, target) in [
        ("Darwin", "arm64", false, "aarch64-apple-darwin"),
        ("Darwin", "x86_64", false, "x86_64-apple-darwin"),
        // An Intel shell under Rosetta, on Apple silicon.
        ("Darwin", "x86_64", true, "aarch64-apple-darwin"),
        ("Linux", "x86_64", false, "x86_64-unknown-linux-gnu"),
        ("Linux", "amd64", false, "x86_64-unknown-linux-gnu"),
        ("Linux", "aarch64", false, "aarch64-unknown-linux-gnu"),
        ("Linux", "arm64", false, "aarch64-unknown-linux-gnu"),
    ] {
        let site = Site::new();
        site.release("latest/download", "0.1.0");
        site.platform(os, arch, translated);
        let out = site.install(&[]);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{os} {arch}: {}",
            text(&out.stderr)
        );
        assert_eq!(
            ran(&site.default_dir().join("godel")),
            format!("godel 0.1.0 {target}"),
            "{os} {arch} translated {translated}"
        );
    }
}

#[test]
fn an_unsupported_platform_is_refused() {
    for (os, arch) in [("FreeBSD", "amd64"), ("Linux", "armv7l"), ("Darwin", "ppc")] {
        let site = Site::new();
        site.release("latest/download", "0.1.0");
        site.platform(os, arch, false);
        let out = site.install(&[]);
        assert_eq!(out.status.code(), Some(1), "{os} {arch}");
        let err = text(&out.stderr);
        assert!(
            err.contains("no godel release for") && err.contains(os) && err.contains(arch),
            "{err}"
        );
        assert!(err.contains("cargo install"), "{err}");
        assert!(!site.default_dir().join("godel").exists());
    }
}

#[test]
fn a_checksum_mismatch_is_refused_and_installs_nothing() {
    let site = Site::new();
    let at = site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    // The archive is not the one the checksums were written for.
    std::fs::write(
        at.join("godel-0.1.0-x86_64-unknown-linux-gnu.tar.gz"),
        "tampered",
    )
    .unwrap();
    let dir = site.default_dir();
    std::fs::create_dir_all(&dir).unwrap();
    executable(&dir.join("godel"), "#!/bin/sh\necho old\n");
    let out = site.install(&[]);
    assert_eq!(out.status.code(), Some(1));
    let err = text(&out.stderr);
    assert!(err.contains("checksum"), "{err}");
    assert_eq!(ran(&dir.join("godel")), "old");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
fn a_release_without_this_platforms_archive_is_refused() {
    let site = Site::new();
    let at = site.release("latest/download", "0.1.0");
    site.platform("Linux", "aarch64", false);
    let sums = std::fs::read_to_string(at.join("SHA256SUMS")).unwrap();
    let kept: String = sums
        .lines()
        .filter(|line| !line.contains("aarch64-unknown-linux-gnu"))
        .map(|line| format!("{line}\n"))
        .collect();
    std::fs::write(at.join("SHA256SUMS"), kept).unwrap();
    let out = site.install(&[]);
    assert_eq!(out.status.code(), Some(1));
    let err = text(&out.stderr);
    assert!(
        err.contains("aarch64-unknown-linux-gnu") && err.contains("SHA256SUMS"),
        "{err}"
    );
    assert!(!site.default_dir().join("godel").exists());
}

#[test]
fn the_install_dir_is_honoured() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Darwin", "arm64", false);
    let custom = site.path("custom/bin");
    let out = site.install(&[("GODEL_INSTALL_DIR", custom.to_str().unwrap())]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        ran(&custom.join("godel")),
        "godel 0.1.0 aarch64-apple-darwin"
    );
    assert!(!site.default_dir().exists());
    let mode = std::fs::metadata(custom.join("godel"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o755);
}

#[test]
fn an_install_replaces_the_binary_there() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Darwin", "arm64", false);
    let dir = site.default_dir();
    std::fs::create_dir_all(&dir).unwrap();
    executable(&dir.join("godel"), "#!/bin/sh\necho old\n");
    let out = site.install(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(ran(&dir.join("godel")), "godel 0.1.0 aarch64-apple-darwin");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
fn a_version_is_fetched_from_its_own_folder() {
    let site = Site::new();
    site.release("latest/download", "0.2.0");
    site.release("download/v0.1.0", "0.1.0");
    site.platform("Linux", "x86_64", false);
    let godel = site.default_dir().join("godel");
    for (asked, got) in [
        (None, "0.2.0"),
        (Some("0.1.0"), "0.1.0"),
        (Some("v0.1.0"), "0.1.0"),
    ] {
        let vars: Vec<(&str, &str)> = asked.map(|v| ("GODEL_VERSION", v)).into_iter().collect();
        let out = site.install(&vars);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{asked:?}: {}",
            text(&out.stderr)
        );
        assert_eq!(ran(&godel), format!("godel {got} x86_64-unknown-linux-gnu"));
    }
    let out = site.install(&[("GODEL_VERSION", "9.9.9")]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("9.9.9"), "{}", text(&out.stderr));
}

#[test]
fn the_next_steps_are_printed_and_a_folder_off_path_is_named() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    let dir = site.default_dir();
    let out = site.install(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let said = text(&out.stdout);
    for step in ["godel install", "godel install claude", "godel\n"] {
        assert!(said.contains(step), "{said}");
    }
    assert!(
        said.contains(&format!("{} is not on your PATH", dir.display())),
        "{said}"
    );
    let on_path = site.search_path(&[&dir]);
    let out = site.install(&[("PATH", &on_path)]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(!text(&out.stdout).contains("not on your PATH"));
}

#[test]
fn the_installer_never_asks_for_root() {
    let script = std::fs::read_to_string(script()).unwrap();
    assert!(!script.contains("sudo"));
    assert!(script.starts_with("#!/bin/sh\n"));
}
