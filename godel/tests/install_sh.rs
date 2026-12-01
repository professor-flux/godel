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

/// A throwaway place: a release site, a home, the stubs' folder, and the
/// folder the installer looks in for a musl loader in place of `/lib`.
struct Site {
    dir: tempfile::TempDir,
}

impl Site {
    fn new() -> Site {
        let site = Site {
            dir: tempfile::tempdir().unwrap(),
        };
        for folder in ["site", "home", "stubs", "lib"] {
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
            // It notes every run, so a test can tell the installer ran none.
            executable(
                &pack.join("godel"),
                &format!(
                    "#!/bin/sh\necho \"$*\" >> '{}'\necho \"godel {version} {target}\"\n",
                    self.path("runs").display()
                ),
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
    /// the shell runs translated by Rosetta; the C library is glibc 2.35
    /// and the userland 64-bit.
    fn platform(&self, os: &str, arch: &str, translated: bool) {
        let stubs = self.path("stubs");
        self.stub("ldd", "echo 'ldd (GNU libc) 2.35'");
        self.libc(Some("2.35"), "64");
        executable(
            &stubs.join("uname"),
            &format!("#!/bin/sh\ncase \"$1\" in -m) echo {arch} ;; *) echo {os} ;; esac\n"),
        );
        executable(
            &stubs.join("sysctl"),
            &format!("#!/bin/sh\necho {}\n", u8::from(translated)),
        );
    }

    /// `getconf`'s answers: glibc's version, none when not glibc, and the
    /// userland's width.
    fn libc(&self, glibc: Option<&str>, bits: &str) {
        let glibc = match glibc {
            Some(version) => format!("echo 'glibc {version}'"),
            None => "exit 1".to_owned(),
        };
        self.stub(
            "getconf",
            &format!("case \"$1\" in GNU_LIBC_VERSION) {glibc} ;; LONG_BIT) echo {bits} ;; *) exit 1 ;; esac"),
        );
    }

    /// A command of that name, first on `PATH`, running `body`.
    fn stub(&self, name: &str, body: &str) {
        executable(
            &self.path("stubs").join(name),
            &format!("#!/bin/sh\n{body}\n"),
        );
    }

    /// Runs the installer with `vars`, with the stubs and the system's own
    /// folders as `PATH` unless `vars` gives one.
    fn install(&self, vars: &[(&str, &str)]) -> Output {
        self.run(&script(), &self.path("home"), vars)
    }

    /// Runs `script` as the installer, in `cwd`.
    fn run(&self, script: &Path, cwd: &Path, vars: &[(&str, &str)]) -> Output {
        let mut command = Command::new("/bin/sh");
        command
            .arg(script)
            .current_dir(cwd)
            .env_clear()
            .env("HOME", self.path("home"))
            .env("PATH", self.search_path(&[]))
            .env("GODEL_LIB_DIR", self.path("lib"))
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

#[test]
fn the_installer_does_not_run_godel_install() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    let dir = site.default_dir();
    let out = site.install(&[("PATH", &site.search_path(&[&dir]))]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    // The fake godel notes every run; the installer ran it never.
    assert!(!site.path("runs").exists());
}

#[test]
fn a_running_godel_keeps_its_own_file() {
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    let dir = site.default_dir();
    std::fs::create_dir_all(&dir).unwrap();
    executable(&dir.join("godel"), "#!/bin/sh\necho old\n");
    // A running daemon holds its binary open, as this does.
    let mut open = std::fs::File::open(dir.join("godel")).unwrap();
    let old = std::fs::metadata(dir.join("godel")).unwrap().ino();
    let out = site.install(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let mut held = String::new();
    open.read_to_string(&mut held).unwrap();
    assert_eq!(held, "#!/bin/sh\necho old\n");
    assert_eq!(open.metadata().unwrap().ino(), old);
    assert_ne!(std::fs::metadata(dir.join("godel")).unwrap().ino(), old);
    assert_eq!(
        ran(&dir.join("godel")),
        "godel 0.1.0 x86_64-unknown-linux-gnu"
    );
}

#[test]
fn another_godel_first_on_path_is_named() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    let dir = site.default_dir();
    let cargo = site.path("home/.cargo/bin");
    std::fs::create_dir_all(&cargo).unwrap();
    executable(&cargo.join("godel"), "#!/bin/sh\necho cargo\n");
    let out = site.install(&[("PATH", &site.search_path(&[&cargo, &dir]))]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let said = text(&out.stdout);
    assert!(
        said.contains(&cargo.join("godel").display().to_string())
            && said.contains(&dir.join("godel").display().to_string())
            && said.contains("cargo uninstall godel"),
        "{said}"
    );
    // The one just installed comes first: nothing to say.
    let out = site.install(&[("PATH", &site.search_path(&[&dir, &cargo]))]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(
        !text(&out.stdout).contains("cargo uninstall"),
        "{}",
        text(&out.stdout)
    );
}

#[test]
fn no_latest_release_points_at_building_from_source() {
    let site = Site::new();
    site.platform("Linux", "x86_64", false);
    let out = site.install(&[]);
    assert_eq!(out.status.code(), Some(1));
    let err = text(&out.stderr);
    assert!(
        err.contains("SHA256SUMS")
            && err.contains(
                "cargo install --locked --git https://github.com/professor-flux/godel godel"
            ),
        "{err}"
    );
}

#[test]
fn an_archive_name_that_leaves_its_folder_is_refused() {
    for name in [
        "godel-x/../../../escaped-x86_64-unknown-linux-gnu.tar.gz",
        "godel-0.1.0;rm-x86_64-unknown-linux-gnu.tar.gz",
    ] {
        let site = Site::new();
        let at = site.release("latest/download", "0.1.0");
        site.platform("Linux", "x86_64", false);
        std::fs::write(
            at.join("SHA256SUMS"),
            format!("{}  {name}\n", "0".repeat(64)),
        )
        .unwrap();
        let out = site.install(&[]);
        assert_eq!(out.status.code(), Some(1), "{name}");
        let err = text(&out.stderr);
        assert!(err.contains("refusing") && err.contains(name), "{err}");
        assert!(!site.default_dir().join("godel").exists());
    }
}

#[test]
fn the_default_download_is_https_only() {
    let site = Site::new();
    site.platform("Linux", "x86_64", false);
    // curl notes how it was asked, and fails.
    site.stub(
        "curl",
        &format!("echo \"$*\" >> '{}'\nexit 22", site.path("curl").display()),
    );
    let mut command = Command::new("/bin/sh");
    let out = command
        .arg(script())
        .env_clear()
        .env("HOME", site.path("home"))
        .env("PATH", site.search_path(&[]))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let asked = std::fs::read_to_string(site.path("curl")).unwrap();
    assert!(
        asked.contains("--proto =https --tlsv1.2")
            && asked.contains(
                "https://github.com/professor-flux/godel/releases/latest/download/SHA256SUMS"
            ),
        "{asked}"
    );
    // A base the user names is fetched as they name it.
    std::fs::remove_file(site.path("curl")).unwrap();
    site.install(&[("GODEL_DOWNLOAD_URL", "http://127.0.0.1:9/r")]);
    let asked = std::fs::read_to_string(site.path("curl")).unwrap();
    assert!(
        !asked.contains("--proto") && asked.contains("http://127.0.0.1:9/r/"),
        "{asked}"
    );
}

#[test]
fn a_script_cut_short_does_nothing() {
    // Piped into sh, a download that stops early runs what came.
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    let whole = std::fs::read_to_string(script()).unwrap();
    let lines: Vec<&str> = whole.lines().collect();
    let cut = site.path("cut.sh");
    for end in 0..lines.len() {
        std::fs::write(&cut, lines[..end].join("\n") + "\n").unwrap();
        let out = site.run(&cut, &site.path("home"), &[]);
        assert!(
            text(&out.stdout).is_empty(),
            "cut at {end}: {}",
            text(&out.stdout)
        );
        assert!(!site.default_dir().exists(), "cut at {end}");
    }
}

#[test]
fn a_path_entry_is_matched_literally() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    let dir = site.default_dir();
    // A trailing slash names the same folder.
    let slashed = PathBuf::from(format!("{}/", dir.display()));
    let out = site.install(&[("PATH", &site.search_path(&[&slashed]))]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(
        !text(&out.stdout).contains("not on your PATH"),
        "{}",
        text(&out.stdout)
    );
    // A relative folder is the one under where the installer runs.
    let home = site.path("home").canonicalize().unwrap();
    let out = site.run(&script(), &home, &[("GODEL_INSTALL_DIR", "rel/bin")]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let absolute = home.join("rel/bin");
    assert_eq!(
        ran(&absolute.join("godel")),
        "godel 0.1.0 x86_64-unknown-linux-gnu"
    );
    let said = text(&out.stdout);
    assert!(
        said.contains(&format!("export PATH=\"{}:$PATH\"", absolute.display())),
        "{said}"
    );
    for written in ["rel/bin", "./rel/bin", "rel/./bin/", "../home/rel/x/../bin"] {
        let out = site.run(
            &script(),
            &home,
            &[
                ("GODEL_INSTALL_DIR", written),
                ("PATH", &site.search_path(&[&absolute])),
            ],
        );
        assert_eq!(
            out.status.code(),
            Some(0),
            "{written}: {}",
            text(&out.stderr)
        );
        let said = text(&out.stdout);
        assert!(
            !said.contains("not on your PATH") && !said.contains("warning"),
            "{written}: {said}"
        );
        assert!(
            said.contains(&format!("installed {}/godel", absolute.display())),
            "{written}: {said}"
        );
    }
}

#[test]
fn a_musl_or_32_bit_linux_is_refused() {
    // musl's ldd says so on stderr and fails; without ldd, its loader is
    // the sign. Neither has glibc's version.
    let loader = |site: &Site| {
        std::fs::write(site.path("lib/ld-musl-x86_64.so.1"), "").unwrap();
        site.stub("ldd", "exit 127");
    };
    let ldd = |site: &Site| site.stub("ldd", "echo 'musl libc (x86_64)' >&2; exit 1");
    for (glibc, bits, sign, said) in [
        (None, "64", Some(&ldd as &dyn Fn(&Site)), "musl"),
        (None, "64", Some(&loader as &dyn Fn(&Site)), "musl"),
        (Some("2.35"), "32", None, "32-bit"),
    ] {
        let site = Site::new();
        site.release("latest/download", "0.1.0");
        site.platform("Linux", "x86_64", false);
        site.libc(glibc, bits);
        if let Some(sign) = sign {
            sign(&site);
        }
        let out = site.install(&[]);
        assert_eq!(out.status.code(), Some(1), "{said}");
        let err = text(&out.stderr);
        assert!(err.contains(said) && err.contains("cargo install"), "{err}");
        assert!(!site.default_dir().join("godel").exists());
    }
}

#[test]
fn a_glibc_older_than_the_builds_is_refused() {
    for version in ["2.34", "2.31", "1.99"] {
        let site = Site::new();
        site.release("latest/download", "0.1.0");
        site.platform("Linux", "x86_64", false);
        site.libc(Some(version), "64");
        let out = site.install(&[]);
        assert_eq!(out.status.code(), Some(1), "{version}");
        let err = text(&out.stderr);
        assert!(
            err.contains(&format!("glibc {version}"))
                && err.contains("2.35")
                && err.contains(
                    "cargo install --locked --git https://github.com/professor-flux/godel godel"
                ),
            "{err}"
        );
        assert!(!site.default_dir().join("godel").exists());
    }
}

#[test]
fn a_glibc_as_new_as_the_builds_installs_even_beside_musl() {
    for version in ["2.35", "2.39", "3.0"] {
        let site = Site::new();
        site.release("latest/download", "0.1.0");
        site.platform("Linux", "x86_64", false);
        site.libc(Some(version), "64");
        // musl-tools puts musl's loader beside glibc's.
        std::fs::write(site.path("lib/ld-musl-x86_64.so.1"), "").unwrap();
        let out = site.install(&[]);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{version}: {}",
            text(&out.stderr)
        );
        assert_eq!(
            ran(&site.default_dir().join("godel")),
            "godel 0.1.0 x86_64-unknown-linux-gnu"
        );
    }
}
