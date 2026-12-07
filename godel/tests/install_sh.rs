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
            // It notes every run, so a test can tell which the installer
            // ran, notes a run given a pipe as its standard input, as the
            // script's own under `curl | sh`, and fails a run whose words
            // are a line of `fail`.
            executable(
                &pack.join("godel"),
                &format!(
                    "#!/bin/sh\necho \"$*\" >> '{runs}'\n\
                     if [ -p /dev/stdin ]; then echo \"$*\" >> '{piped}'; fi\n\
                     if [ -e '{fail}' ] && grep -qxF -- \"$*\" '{fail}'; then\n\
                     echo \"godel $*: it broke\" >&2\nexit 2\nfi\n\
                     echo \"godel {version} {target}\"\n",
                    runs = self.path("runs").display(),
                    piped = self.path("piped").display(),
                    fail = self.path("fail").display(),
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

    /// Runs `script` as the installer, in `cwd`, its output read through
    /// pipes, so at no terminal.
    fn run(&self, script: &Path, cwd: &Path, vars: &[(&str, &str)]) -> Output {
        let mut command = Command::new("/bin/sh");
        command
            .arg(script)
            .current_dir(cwd)
            .env_clear()
            .envs(self.vars(vars));
        command.output().unwrap()
    }

    /// The installer's environment: the test's defaults, then `vars`.
    fn vars(&self, vars: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut all = vec![
            ("HOME".to_owned(), self.path("home").display().to_string()),
            ("PATH".to_owned(), self.search_path(&[])),
            (
                "GODEL_LIB_DIR".to_owned(),
                self.path("lib").display().to_string(),
            ),
            (
                "GODEL_DOWNLOAD_URL".to_owned(),
                format!("file://{}", self.path("site").display()),
            ),
        ];
        all.extend(
            vars.iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
        );
        all
    }

    /// Runs the installer at a terminal of its own, its standard input
    /// empty, typing each of `answers` once one more question is on the
    /// screen. What the terminal showed, and the exit code.
    fn install_at_terminal(&self, vars: &[(&str, &str)], answers: &[&str]) -> Terminal {
        self.install_seated(Seat::Terminal, vars, answers)
    }

    /// Runs the installer seated as `seat`, its terminal a pty of its own.
    /// At `Terminal` and `Piped`, each of `answers` is typed once one more
    /// question is on the screen; else all are typed at once, before any
    /// is asked. An answer of Ctrl-D is typed alone, any other with Enter.
    fn install_seated(&self, seat: Seat, vars: &[(&str, &str)], answers: &[&str]) -> Terminal {
        self.install_sized(seat, 200, vars, answers)
    }

    /// As `install_seated`, at a terminal `columns` wide.
    fn install_sized(
        &self,
        seat: Seat,
        columns: u16,
        vars: &[(&str, &str)],
        answers: &[&str],
    ) -> Terminal {
        use std::io::{Read, Write};
        use std::process::Stdio;
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        let (pty, pts) = pty_process::blocking::open().unwrap();
        pty.resize(pty_process::Size::new(40, columns)).unwrap();
        let mut child = if seat == Seat::Uncontrolled {
            // A new session, with no controlling terminal, so `/dev/tty`
            // does not open, though its output is a terminal.
            let terminal = {
                use std::os::fd::AsFd;
                std::fs::File::from(pts.as_fd().try_clone_to_owned().unwrap())
            };
            drop(pts);
            Command::new("/usr/bin/perl")
                .args([
                    "-MPOSIX",
                    "-e",
                    "POSIX::setsid() or die qq(setsid: $!); exec @ARGV or die qq(exec: $!)",
                    "/bin/sh",
                ])
                .arg(script())
                .current_dir(self.path("home"))
                .env_clear()
                .envs(self.vars(vars))
                .stdin(Stdio::null())
                .stdout(terminal.try_clone().unwrap())
                .stderr(terminal)
                .spawn()
                .unwrap()
        } else {
            let mut command = pty_process::blocking::Command::new("/bin/sh");
            // Piped, the script comes on standard input, as from curl.
            if seat != Seat::Piped {
                command = command.arg(script());
            }
            command = command
                .current_dir(self.path("home"))
                .env_clear()
                .envs(self.vars(vars));
            command = if seat == Seat::Piped {
                command.stdin(Stdio::piped())
            } else {
                command.stdin(Stdio::null())
            };
            if seat == Seat::OutputElsewhere {
                command = command.stdout(Stdio::piped());
            }
            if seat == Seat::ErrorElsewhere {
                command = command.stderr(Stdio::piped());
            }
            command.spawn(pts).unwrap()
        };
        if let Some(mut stdin) = child.stdin.take() {
            let text = std::fs::read(script()).unwrap();
            std::thread::spawn(move || stdin.write_all(&text));
        }
        let piped: Option<Box<dyn Read + Send>> = match (child.stdout.take(), child.stderr.take()) {
            (Some(stdout), _) => Some(Box::new(stdout)),
            (None, Some(stderr)) => Some(Box::new(stderr)),
            (None, None) => None,
        };
        let elsewhere = piped.map(|mut piped| {
            std::thread::spawn(move || {
                let mut out = String::new();
                piped.read_to_string(&mut out).unwrap();
                out
            })
        });
        let mut pty = std::fs::File::from(std::os::fd::OwnedFd::from(pty));
        let typed = |pty: &mut std::fs::File, answer: &str| {
            let keys = if answer == "\u{4}" {
                answer.to_owned()
            } else {
                format!("{answer}\n")
            };
            pty.write_all(keys.as_bytes()).unwrap();
        };
        let waits = matches!(seat, Seat::Terminal | Seat::Piped);
        if !waits {
            for answer in answers {
                typed(&mut pty, answer);
            }
        }
        let mut reader = pty.try_clone().unwrap();
        let (sender, chunks) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            // The terminal ends with an error, or nothing, once the
            // installer and its children have closed it.
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || sender.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let deadline = Instant::now() + Duration::from_secs(30);
        // As the terminal got it, carriage returns and all.
        let mut shown = String::new();
        let take = |shown: &mut String, wait: Duration| match chunks.recv_timeout(wait) {
            Ok(chunk) => {
                shown.push_str(&String::from_utf8_lossy(&chunk));
                true
            }
            Err(_) => false,
        };
        for (asked, answer) in answers.iter().enumerate().filter(|_| waits) {
            while questions(&shown) <= asked {
                assert!(
                    Instant::now() < deadline,
                    "question {} never came:\n{shown}",
                    asked + 1
                );
                take(&mut shown, Duration::from_millis(100));
            }
            typed(&mut pty, answer);
        }
        let code = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status.code();
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                panic!("the installer never ended:\n{shown}");
            }
            take(&mut shown, Duration::from_millis(50));
        };
        while take(&mut shown, Duration::from_millis(500)) {}
        let elsewhere = elsewhere
            .map(|reading| reading.join().unwrap())
            .unwrap_or_default();
        Terminal {
            code,
            shown: shown.replace('\r', ""),
            raw: shown,
            elsewhere,
        }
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

/// How an installer run meets its terminal.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Seat {
    /// The terminal is its controlling one, its output and its error; the
    /// script is named as an argument and standard input is empty.
    Terminal,
    /// As `Terminal`, but the script comes on standard input, a pipe, as
    /// under `curl … | sh`.
    Piped,
    /// The terminal is its controlling one and its error, but its output
    /// goes to a pipe.
    OutputElsewhere,
    /// The terminal is its controlling one and its output, but its error
    /// goes to a pipe, as to a log file.
    ErrorElsewhere,
    /// The terminal is its output and its error, but it has no controlling
    /// terminal, so `/dev/tty` does not open.
    Uncontrolled,
}

/// An installer run at a terminal: what it showed there, what it wrote to
/// a pipe (`Seat::OutputElsewhere`, `Seat::ErrorElsewhere`), and how it
/// ended.
struct Terminal {
    code: Option<i32>,
    shown: String,
    /// What it showed, carriage returns kept.
    raw: String,
    elsewhere: String,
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

/// How many questions `shown` asked, defaulting to yes or to no.
fn questions(shown: &str) -> usize {
    shown.matches("[Y/n]").count() + shown.matches("[y/N]").count()
}

/// Whether `shown` is plain: ASCII, with no escape codes.
fn plain(shown: &str) -> bool {
    shown.is_ascii() && !shown.contains('\u{1b}')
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
fn nothing_runs_at_no_terminal_or_with_setup_none() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&["claude", "codex"]);
    let dir = site.default_dir();
    // At no terminal, by default and as asked, and at one when told none.
    for setup in [None, Some("ask"), Some("none")] {
        let path = site.search_path(&[&dir]);
        let mut vars = vec![("PATH", path.as_str())];
        vars.extend(setup.map(|setup| ("GODEL_SETUP", setup)));
        let out = site.install(&vars);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        assert!(text(&out.stdout).contains(NEXT), "{}", text(&out.stdout));
        // The fake godel notes every run; the installer ran it never.
        assert!(!site.path("runs").exists(), "{setup:?}");
    }
    let shown = site.install_at_terminal(&[("GODEL_SETUP", "none")], &[]);
    assert_eq!(shown.code, Some(0), "{}", shown.shown);
    assert!(
        shown.shown.contains(NEXT) && !shown.shown.contains("[Y/n]"),
        "{}",
        shown.shown
    );
    assert!(!site.path("runs").exists());
}

#[test]
fn output_off_the_terminal_asks_nothing() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&["claude"]);
    // `/dev/tty` opens, and holds a yes for each step, but what the
    // installer prints goes to a pipe, where no one reads a question.
    let shown = site.install_seated(Seat::OutputElsewhere, &[], &["y", "y"]);
    assert_eq!(shown.code, Some(0), "{}{}", shown.shown, shown.elsewhere);
    assert!(site.runs().is_empty(), "{}", shown.elsewhere);
    assert!(shown.elsewhere.contains(NEXT), "{}", shown.elsewhere);
    assert!(
        !shown.elsewhere.contains("[Y/n]") && !shown.shown.contains("[Y/n]"),
        "{}{}",
        shown.shown,
        shown.elsewhere
    );
}

#[test]
fn no_terminal_to_open_asks_nothing() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&["claude"]);
    // What the installer prints is shown on a terminal, but it has no
    // controlling terminal, so `/dev/tty`, where answers come from, does
    // not open.
    let shown = site.install_seated(Seat::Uncontrolled, &[], &["y", "y"]);
    assert_eq!(shown.code, Some(0), "{}", shown.shown);
    assert!(site.runs().is_empty(), "{}", shown.shown);
    assert!(
        shown.shown.contains(NEXT) && !shown.shown.contains("[Y/n]"),
        "{}",
        shown.shown
    );
}

#[test]
fn the_script_on_standard_input_is_never_a_steps_input() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&["claude"]);
    // As under `curl … | sh`: the script comes on standard input, and the
    // answers from the terminal.
    let shown = site.install_seated(Seat::Piped, &[], &["y", "y"]);
    assert_eq!(shown.code, Some(0), "{}", shown.shown);
    assert_eq!(
        site.runs(),
        ["install", "install claude"],
        "{}",
        shown.shown
    );
    // Neither step was given the pipe the script came down.
    assert!(!site.path("piped").exists(), "{}", shown.shown);
    assert!(
        shown
            .shown
            .ends_with("next:\n  godel                  # open the view\n"),
        "{}",
        shown.shown
    );
}

#[test]
fn an_end_of_input_at_a_question_is_a_no() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&["claude"]);
    // Ctrl-D at the first question, then yes at the next.
    let shown = site.install_at_terminal(&[], &["\u{4}", "y"]);
    assert_eq!(shown.code, Some(0), "{}", shown.shown);
    assert_eq!(site.runs(), ["install claude"], "{}", shown.shown);
    let next = shown.shown.split("next:\n").nth(1).unwrap_or_default();
    assert!(next.contains("godel install "), "{}", shown.shown);
}

/// The steps the installer prints when it sets nothing up.
const NEXT: &str = "
next:
  godel install          # the daemon, as your user service
  godel install claude   # and/or: codex, opencode, pi, agy
  godel
";

impl Site {
    /// Stub programs, first on `PATH`, for these agents.
    fn agents(&self, names: &[&str]) {
        for name in names {
            self.stub(name, "exit 0");
        }
    }

    /// Makes the fake godel fail when run with these words.
    fn fails(&self, words: &str) {
        let mut fail = std::fs::read_to_string(self.path("fail")).unwrap_or_default();
        fail.push_str(words);
        fail.push('\n');
        std::fs::write(self.path("fail"), fail).unwrap();
    }

    /// Each run of the fake godel, its words.
    fn runs(&self) -> Vec<String> {
        std::fs::read_to_string(self.path("runs"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

#[test]
fn at_a_terminal_each_step_is_asked_and_yes_runs_it() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&["claude", "codex"]);
    // Enter takes the default, yes.
    let shown = site.install_at_terminal(&[], &["", "y", "yes"]);
    assert_eq!(shown.code, Some(0), "{}", shown.shown);
    assert_eq!(
        site.runs(),
        ["install", "install claude", "install codex"],
        "{}",
        shown.shown
    );
    let said = &shown.shown;
    for question in [
        "Start the godel daemon as your user service? [Y/n]",
        "Hook up claude? [Y/n]",
        "Hook up codex? [Y/n]",
    ] {
        assert_eq!(said.matches(question).count(), 1, "{said}");
    }
    assert_eq!(said.matches("[Y/n]").count(), 3, "{said}");
    // The agents not found are named once, with how to add them.
    assert_eq!(
        said.lines()
            .filter(|line| line.contains("opencode"))
            .count(),
        1,
        "{said}"
    );
    assert!(
        said.contains("skipped pi, opencode, agy: not found on your PATH")
            && said.contains("godel install <agent>"),
        "{said}"
    );
    // Each step is named as it runs, and ends with a word.
    for done in [
        "starting the daemon... ok",
        "hooking up claude... ok",
        "hooking up codex... ok",
    ] {
        assert!(said.contains(done), "{said}");
    }
    assert!(
        said.ends_with("next:\n  godel                  # open the view\n"),
        "{said}"
    );
}

#[test]
fn no_to_the_daemon_still_asks_for_the_agents() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Darwin", "arm64", false);
    site.agents(&["claude", "codex", "opencode", "pi", "agy"]);
    let shown = site.install_at_terminal(&[], &["n", "y", "no", "Y", "N", "n"]);
    assert_eq!(shown.code, Some(0), "{}", shown.shown);
    assert_eq!(
        site.runs(),
        ["install claude", "install opencode"],
        "{}",
        shown.shown
    );
    let said = &shown.shown;
    assert!(!said.contains("skipped"), "{said}");
    // What was said no to is left for later.
    let next = said.split("next:\n").nth(1).unwrap_or_default();
    for left in [
        "godel install ",
        "godel install pi",
        "godel install codex",
        "godel install agy",
        "godel ",
    ] {
        assert!(next.contains(left), "{said}");
    }
    assert!(
        !next.contains("claude") && !next.contains("opencode"),
        "{said}"
    );
}

#[test]
fn an_answer_that_is_neither_is_asked_again() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    let shown = site.install_at_terminal(&[], &["maybe", "n"]);
    assert_eq!(shown.code, Some(0), "{}", shown.shown);
    assert!(site.runs().is_empty(), "{}", shown.shown);
    assert!(
        shown
            .shown
            .contains("skipped claude, pi, opencode, codex, agy: not found on your PATH"),
        "{}",
        shown.shown
    );
}

#[test]
fn a_failing_step_names_its_retry_and_the_rest_still_run() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&["claude", "codex"]);
    site.fails("install");
    site.fails("install claude");
    // A folder whose name a shell would split, or end a quote at.
    let dir = site.path("home/it's mine/bin");
    let out = site.install(&[
        ("GODEL_SETUP", "all"),
        ("GODEL_INSTALL_DIR", dir.to_str().unwrap()),
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stdout));
    assert_eq!(site.runs(), ["install", "install claude", "install codex"]);
    let err = text(&out.stderr);
    let mut again = Vec::new();
    for words in ["install", "install claude"] {
        // godel's own error, then how to run the step again.
        assert!(err.contains(&format!("godel {words}: it broke")), "{err}");
        let retry = err
            .lines()
            .find_map(|line| {
                line.strip_prefix(&format!("error: godel {words} failed; run it again: "))
            })
            .unwrap_or_else(|| panic!("no retry for {words}: {err}"));
        again.push(retry.to_owned());
    }
    assert!(!err.contains("install codex"), "{err}");
    // Each retry, pasted into a shell, runs that step with that godel.
    std::fs::remove_file(site.path("runs")).unwrap();
    for retry in &again {
        Command::new("/bin/sh")
            .args(["-c", retry])
            .status()
            .unwrap();
    }
    assert_eq!(site.runs(), ["install", "install claude"], "{again:?}");
    let said = text(&out.stdout);
    let next = said.split("next:\n").nth(1).unwrap_or_default();
    assert!(
        next.contains("godel install ") && next.contains("godel install claude"),
        "{said}"
    );
    assert!(!next.contains("codex"), "{said}");
    assert!(dir.join("godel").exists());

    // At a terminal the same, every chosen step tried.
    std::fs::remove_file(site.path("runs")).unwrap();
    let shown = site.install_at_terminal(&[], &["y", "y", "n"]);
    assert_eq!(shown.code, Some(1), "{}", shown.shown);
    assert_eq!(
        site.runs(),
        ["install", "install claude"],
        "{}",
        shown.shown
    );
}

#[test]
fn setup_all_runs_every_step_without_a_terminal() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&["pi", "codex"]);
    let out = site.install(&[("GODEL_SETUP", "all")]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(site.runs(), ["install", "install pi", "install codex"]);
    let said = text(&out.stdout);
    assert!(!said.contains("[Y/n]"), "{said}");
    assert!(
        said.contains("skipped claude, opencode, agy: not found on your PATH"),
        "{said}"
    );
}

#[test]
fn an_unknown_setup_is_refused_before_any_download() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.stub(
        "curl",
        &format!("echo \"$*\" >> '{}'\nexit 22", site.path("curl").display()),
    );
    for setup in ["yes", "ALL", "ask "] {
        let out = site.install(&[("GODEL_SETUP", setup)]);
        assert_eq!(out.status.code(), Some(1), "{setup:?}");
        let err = text(&out.stderr);
        assert!(
            err.contains(&format!("GODEL_SETUP is '{setup}'")) && err.contains("ask, all or none"),
            "{err}"
        );
        assert!(!site.path("curl").exists(), "{setup:?}");
        assert!(!site.default_dir().exists());
    }
}

#[test]
fn the_installed_godel_is_the_one_run() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&["claude"]);
    let dir = site.default_dir();
    let cargo = site.path("home/.cargo/bin");
    site.old_godel(&cargo, "godel 0.0.9");
    // Another godel comes first on PATH; switched to the new one, each
    // step runs the new one.
    let path = site.search_path(&[&cargo, &dir]);
    let shown = site.install_at_terminal(&[("PATH", &path)], &["y", "y", "y"]);
    assert_eq!(shown.code, Some(0), "{}", shown.shown);
    assert_eq!(
        site.runs(),
        ["install", "install claude"],
        "{}",
        shown.shown
    );
    assert!(!site.path("other").exists(), "{}", shown.shown);
}

#[test]
fn the_installer_offers_every_agent_godel_installs_into() {
    // godel's own help names each agent `godel install` takes.
    let help = Command::new(env!("CARGO_BIN_EXE_godel"))
        .arg("--help")
        .output()
        .unwrap();
    let help = text(&help.stdout);
    let mut godels: Vec<&str> = help
        .lines()
        .filter_map(|line| line.trim().strip_prefix("godel install "))
        .filter_map(|rest| rest.strip_suffix(" [--remove]"))
        .collect();
    assert!(!godels.is_empty(), "{help}");
    let script = std::fs::read_to_string(script()).unwrap();
    let line = script
        .lines()
        .find_map(|line| line.strip_prefix("agents=\""))
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap();
    let mut offered: Vec<&str> = line.split(' ').collect();
    godels.sort_unstable();
    offered.sort_unstable();
    assert_eq!(offered, godels);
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
    // GitHub's own downloads give up on a dead address and try again too.
    for flag in [
        "--connect-timeout 10",
        "--retry 3",
        "--retry-delay 1",
        "--retry-connrefused",
    ] {
        assert!(asked.contains(flag), "{flag}: {asked}");
    }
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
            said.contains(&format!("installing... ok: {}/godel", absolute.display())),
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

/// The script that stamps a release's copy of the installer.
fn stamper() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/stamp-install.sh")
}

/// Runs `stamper` with `args`.
fn stamp(stamper: &Path, args: &[&str]) -> Output {
    Command::new("/bin/sh")
        .arg(stamper)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn a_stamped_copy_installs_its_own_release() {
    let site = Site::new();
    site.release("latest/download", "0.3.0");
    site.release("download/v0.2.0-rc.1", "0.2.0-rc.1");
    site.release("download/v0.1.0", "0.1.0");
    site.platform("Linux", "x86_64", false);
    let godel = site.default_dir().join("godel");
    let stamped = site.path("stamped.sh");
    let out = stamp(&stamper(), &["v0.2.0-rc.1", stamped.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    // Its own release by default; another named; the latest asked for.
    for (asked, got) in [
        (None, "0.2.0-rc.1"),
        (Some("0.1.0"), "0.1.0"),
        (Some("latest"), "0.3.0"),
    ] {
        let vars: Vec<(&str, &str)> = asked.map(|v| ("GODEL_VERSION", v)).into_iter().collect();
        let out = site.run(&stamped, &site.path("home"), &vars);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{asked:?}: {}",
            text(&out.stderr)
        );
        assert_eq!(ran(&godel), format!("godel {got} x86_64-unknown-linux-gnu"));
    }
    // The repository's own copy, unstamped, installs the latest, by
    // default or asked for by name.
    for vars in [&[][..], &[("GODEL_VERSION", "latest")][..]] {
        std::fs::remove_file(&godel).unwrap();
        let out = site.install(vars);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        assert_eq!(ran(&godel), "godel 0.3.0 x86_64-unknown-linux-gnu");
    }
    // The stamp changed that one line and nothing else.
    let ours = std::fs::read_to_string(script()).unwrap();
    let theirs = std::fs::read_to_string(&stamped).unwrap();
    let changed: Vec<(&str, &str)> = ours
        .lines()
        .zip(theirs.lines())
        .filter(|(a, b)| a != b)
        .collect();
    assert_eq!(changed, [("release=", "release=0.2.0-rc.1")]);
    assert_eq!(ours.lines().count(), theirs.lines().count());
}

#[test]
fn a_stamp_that_does_not_take_fails() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("scripts")).unwrap();
    let copy = dir.path().join("scripts/stamp-install.sh");
    std::fs::copy(stamper(), &copy).unwrap();
    let out_file = dir.path().join("out.sh");
    let out_arg = out_file.to_str().unwrap();
    // An installer with no line to stamp.
    let whole = std::fs::read_to_string(script()).unwrap();
    let without: String = whole
        .lines()
        .filter(|line| *line != "release=")
        .map(|line| format!("{line}\n"))
        .collect();
    std::fs::write(dir.path().join("install.sh"), without).unwrap();
    let out = stamp(&copy, &["0.2.0", out_arg]);
    assert_ne!(out.status.code(), Some(0));
    assert!(
        text(&out.stderr).contains("did not take"),
        "{}",
        text(&out.stderr)
    );
    assert!(!out_file.exists());
    // A version that is not one.
    for bad in ["", "latest", "0.2", "0.2.0/../x", "0.2.0 rm"] {
        let out = stamp(&stamper(), &[bad, out_arg]);
        assert_ne!(out.status.code(), Some(0), "{bad:?}");
        assert!(!out_file.exists(), "{bad:?}");
    }
}

#[test]
fn a_checksums_line_for_the_installer_is_passed_over() {
    let site = Site::new();
    let at = site.release("latest/download", "0.1.0");
    site.platform("Linux", "aarch64", false);
    // A release lists its install.sh too, first as sorted.
    std::fs::write(at.join("install.sh"), "#!/bin/sh\n").unwrap();
    let sums = std::fs::read_to_string(at.join("SHA256SUMS")).unwrap();
    std::fs::write(
        at.join("SHA256SUMS"),
        format!("{}  install.sh\n{sums}", "a".repeat(64)),
    )
    .unwrap();
    let out = site.install(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        ran(&site.default_dir().join("godel")),
        "godel 0.1.0 aarch64-unknown-linux-gnu"
    );
}

impl Site {
    /// A godel installed another way, in `folder`: `--version` says
    /// `version`, and any other run is noted in `other`.
    fn old_godel(&self, folder: &Path, version: &str) -> PathBuf {
        std::fs::create_dir_all(folder).unwrap();
        let godel = folder.join("godel");
        executable(
            &godel,
            &format!(
                "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '{version}'; exit 0; fi\n\
                 echo \"$*\" >> '{}'\n",
                self.path("other").display()
            ),
        );
        godel
    }

    /// The service file `godel install` writes on `os`, in this home,
    /// naming `exe`, from godel's own templates.
    fn service(&self, os: &str, exe: &Path) -> PathBuf {
        let home = self.path("home");
        let (file, template) = match os {
            "Darwin" => (
                "Library/LaunchAgents/godel.plist",
                include_str!("../godel.plist"),
            ),
            _ => (
                ".config/systemd/user/godel.service",
                include_str!("../godel.service"),
            ),
        };
        let file = home.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let exe = exe.display().to_string();
        let bin = exe.rsplit_once('/').unwrap().0.to_owned();
        std::fs::write(
            &file,
            template
                .replace("@GODEL@", &exe)
                .replace("@BIN@", &bin)
                .replace("@HOME@", &home.display().to_string()),
        )
        .unwrap();
        file
    }

    /// A curl that notes its words in `curl`, says on standard output that
    /// it started, waits a little, then fetches a `file://` URL as curl
    /// would.
    fn slow_curl(&self) {
        self.stub(
            "curl",
            &format!(
                "echo \"$*\" >> '{}'\nout=\nurl=\nwhile [ $# -gt 0 ]; do\n\
                 case \"$1\" in -o) out=\"$2\"; shift ;; file://*) url=\"$1\" ;; esac\n\
                 shift\ndone\necho \"<<curl ${{url##*/}}>>\"\nsleep 0.3\n\
                 [ -e \"${{url#file://}}\" ] || exit 22\ncp \"${{url#file://}}\" \"$out\"",
                self.path("curl").display()
            ),
        );
    }
}

/// The new question, and the hint at how to switch later.
const SWITCH: &str = "Switch your daemon and agents to the new godel? [y/N]";

#[test]
fn another_godel_in_use_is_named_and_no_leaves_it_be() {
    for (os, on_path, in_service) in [
        ("Darwin", true, true),
        ("Linux", true, true),
        ("Darwin", false, true),
        ("Linux", true, false),
    ] {
        let site = Site::new();
        site.release("latest/download", "0.1.0");
        site.platform(os, if os == "Darwin" { "arm64" } else { "x86_64" }, false);
        site.agents(&["claude"]);
        let dir = site.default_dir();
        let cargo = site.path("home/.cargo/bin");
        let old = site.old_godel(&cargo, "godel 0.0.9 (abc1234)");
        let service = in_service.then(|| site.service(os, &old));
        let before = service.as_ref().map(|file| std::fs::read(file).unwrap());
        let path = if on_path {
            site.search_path(&[&cargo, &dir])
        } else {
            site.search_path(&[&dir])
        };
        // Enter takes the default, no; then a typed no; then an end of
        // input, a no too.
        for answer in ["", "n", "\u{4}"] {
            let shown = site.install_at_terminal(&[("PATH", &path)], &[answer]);
            let said = &shown.shown;
            let case = format!("{os} path {on_path} service {in_service} {answer:?}");
            assert_eq!(shown.code, Some(0), "{case}: {said}");
            assert!(
                said.contains(&format!(
                    "godel 0.0.9 (abc1234) is already installed at {}",
                    old.display()
                )),
                "{case}: {said}"
            );
            assert_eq!(said.matches(SWITCH).count(), 1, "{case}: {said}");
            assert_eq!(questions(said), 1, "{case}: {said}");
            assert!(site.runs().is_empty(), "{case}: {said}");
            assert!(!site.path("other").exists(), "{case}: {said}");
            assert_eq!(
                service.as_ref().map(|file| std::fs::read(file).unwrap()),
                before,
                "{case}"
            );
            // How to switch later, with the new godel by its full path.
            let new = dir.join("godel").display().to_string();
            assert!(
                said.contains(&format!("'{new}' install "))
                    && said.contains(&format!("'{new}' install <agent>")),
                "{case}: {said}"
            );
            // And how to fix PATH, when the old one comes first.
            assert_eq!(
                said.contains(&format!("put {} before {}", dir.display(), cargo.display())),
                on_path,
                "{case}: {said}"
            );
        }
    }
}

#[test]
fn another_godel_in_use_at_no_terminal_sets_nothing_up() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&["claude"]);
    let dir = site.default_dir();
    let old = site.old_godel(&site.path("home/.cargo/bin"), "godel 0.0.9");
    site.service("Linux", &old);
    for setup in ["ask", "none"] {
        let out = site.install(&[("GODEL_SETUP", setup), ("PATH", &site.search_path(&[&dir]))]);
        let said = text(&out.stdout);
        assert_eq!(out.status.code(), Some(0), "{setup}: {}", text(&out.stderr));
        assert!(said.contains("runs your daemon"), "{setup}: {said}");
        assert!(site.runs().is_empty() && !site.path("other").exists());
        assert!(
            said.contains(&format!("'{}' install ", dir.join("godel").display())),
            "{setup}: {said}"
        );
    }
}

#[test]
fn yes_to_switching_runs_the_steps_with_the_new_godel() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Darwin", "arm64", false);
    site.agents(&["claude"]);
    let dir = site.default_dir();
    let cargo = site.path("home/.cargo/bin");
    let old = site.old_godel(&cargo, "godel 0.0.9 (abc1234)");
    site.service("Darwin", &old);
    let path = site.search_path(&[&cargo, &dir]);
    let shown = site.install_at_terminal(&[("PATH", &path)], &["y", "y", "y"]);
    let said = &shown.shown;
    assert_eq!(shown.code, Some(0), "{said}");
    assert_eq!(site.runs(), ["install", "install claude"], "{said}");
    assert!(!site.path("other").exists(), "{said}");
    assert_eq!(questions(said), 3, "{said}");
    // `godel` would run the old one, which the moved daemon refuses.
    let after = said.split(SWITCH).nth(1).unwrap_or_default();
    assert!(
        after.contains(&format!("put {} before {}", dir.display(), cargo.display())),
        "{said}"
    );
}

#[test]
fn setup_all_leaves_another_godels_daemon_alone() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&["claude"]);
    let dir = site.default_dir();
    let old = site.old_godel(&site.path("home/.cargo/bin"), "godel 0.0.9");
    let service = site.service("Linux", &old);
    let before = std::fs::read(&service).unwrap();
    let out = site.install(&[("GODEL_SETUP", "all"), ("PATH", &site.search_path(&[&dir]))]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(site.runs().is_empty(), "{said}");
    assert!(!site.path("other").exists(), "{said}");
    assert_eq!(std::fs::read(&service).unwrap(), before);
    assert!(
        said.contains("GODEL_SETUP=all") && said.contains("nothing was set up"),
        "{said}"
    );
    assert!(
        said.contains(&format!("'{}' install ", dir.join("godel").display())),
        "{said}"
    );
}

#[test]
fn a_service_of_the_godel_just_installed_is_an_upgrade() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&["claude"]);
    let dir = site.default_dir();
    site.service("Linux", &dir.join("godel"));
    let path = site.search_path(&[&dir]);
    let shown = site.install_at_terminal(&[("PATH", &path)], &["y", "y"]);
    let said = &shown.shown;
    assert_eq!(shown.code, Some(0), "{said}");
    assert!(
        !said.contains("[y/N]") && !said.contains("already installed"),
        "{said}"
    );
    assert_eq!(site.runs(), ["install", "install claude"], "{said}");
}

#[test]
fn output_off_a_terminal_is_plain() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&["claude"]);
    let out = site.install(&[("GODEL_SETUP", "all"), ("TERM", "xterm-256color")]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let said = text(&out.stdout) + &text(&out.stderr);
    assert!(plain(&said), "{said}");
    // One line a step, each ended with a plain word.
    for step in [
        "finding the release... ok",
        "checking the checksum... ok",
        "starting the daemon... ok",
        "hooking up claude... ok",
    ] {
        assert_eq!(said.matches(step).count(), 1, "{step}: {said}");
    }
    // A failure says so in words too.
    site.fails("install");
    let out = site.install(&[("GODEL_SETUP", "all")]);
    let said = text(&out.stdout) + &text(&out.stderr);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        plain(&said) && said.contains("starting the daemon... failed"),
        "{said}"
    );
}

#[test]
fn a_terminal_gets_symbols_and_colour_unless_told_not_to() {
    for (vars, fancy) in [
        (&[("TERM", "xterm-256color")][..], true),
        (&[("TERM", "xterm-256color"), ("NO_COLOR", "1")][..], false),
        // An empty NO_COLOR is as unset.
        (&[("TERM", "xterm-256color"), ("NO_COLOR", "")][..], true),
        (&[("TERM", "dumb")][..], false),
        (&[][..], false),
    ] {
        let site = Site::new();
        site.release("latest/download", "0.1.0");
        site.platform("Linux", "x86_64", false);
        site.agents(&["claude"]);
        let shown = site.install_at_terminal(vars, &["y", "y"]);
        let said = &shown.shown;
        assert_eq!(shown.code, Some(0), "{vars:?}: {said}");
        assert_eq!(site.runs(), ["install", "install claude"], "{vars:?}");
        assert_eq!(!plain(said), fancy, "{vars:?}: {said}");
        assert_eq!(said.contains('✓'), fancy, "{vars:?}: {said}");
        assert!(said.contains("godel installer"), "{vars:?}: {said}");
    }
}

#[test]
fn each_step_is_named_before_it_starts() {
    for vars in [&[][..], &[("TERM", "xterm-256color")][..]] {
        let site = Site::new();
        site.release("latest/download", "0.1.0");
        site.platform("Linux", "x86_64", false);
        site.slow_curl();
        let shown = site.install_at_terminal(vars, &["n"]);
        let said = &shown.shown;
        assert_eq!(shown.code, Some(0), "{vars:?}: {said}");
        let at = |what: &str| {
            said.find(what)
                .unwrap_or_else(|| panic!("{what} not shown: {said}"))
        };
        assert!(
            at("finding the release") < at("<<curl SHA256SUMS>>"),
            "{said}"
        );
        assert!(
            at("downloading") < at("<<curl godel-0.1.0-x86_64-unknown-linux-gnu.tar.gz>>"),
            "{said}"
        );
        assert!(at("<<curl SHA256SUMS>>") < at("downloading"), "{said}");
    }
}

#[test]
fn every_download_gives_up_on_a_dead_address_and_tries_again() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.slow_curl();
    let out = site.install(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let asked = std::fs::read_to_string(site.path("curl")).unwrap();
    assert_eq!(asked.lines().count(), 2, "{asked}");
    for line in asked.lines() {
        for flag in [
            "--connect-timeout 10",
            "--retry 3",
            "--retry-delay 1",
            "--retry-connrefused",
        ] {
            assert!(line.contains(flag), "{flag}: {line}");
        }
    }
}

#[test]
fn another_godel_in_use_with_setup_none_at_a_terminal_asks_nothing() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Darwin", "arm64", false);
    site.agents(&["claude"]);
    let dir = site.default_dir();
    let cargo = site.path("home/.cargo/bin");
    let old = site.old_godel(&cargo, "godel 0.0.9");
    let service = site.service("Darwin", &old);
    let before = std::fs::read(&service).unwrap();
    let path = site.search_path(&[&cargo, &dir]);
    let shown = site.install_at_terminal(&[("PATH", &path), ("GODEL_SETUP", "none")], &[]);
    let said = &shown.shown;
    assert_eq!(shown.code, Some(0), "{said}");
    assert_eq!(questions(said), 0, "{said}");
    assert!(
        site.runs().is_empty() && !site.path("other").exists(),
        "{said}"
    );
    assert_eq!(std::fs::read(&service).unwrap(), before);
    assert!(said.contains("nothing was set up"), "{said}");
    assert!(
        said.contains(&format!("'{}' install ", dir.join("godel").display())),
        "{said}"
    );
}

#[test]
fn two_other_godels_are_each_named() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&["claude"]);
    let dir = site.default_dir();
    let cargo = site.path("home/.cargo/bin");
    let first = site.old_godel(&cargo, "godel 0.0.8 (aaa1111)");
    let served = site.old_godel(&site.path("home/opt"), "godel 0.0.9 (bbb2222)");
    site.service("Linux", &served);
    let path = site.search_path(&[&cargo, &dir]);
    let shown = site.install_at_terminal(&[("PATH", &path)], &[""]);
    let said = &shown.shown;
    assert_eq!(shown.code, Some(0), "{said}");
    assert!(
        said.contains(&format!(
            "godel 0.0.8 (aaa1111) is already installed at {} and comes first on your PATH",
            first.display()
        )),
        "{said}"
    );
    assert!(
        said.contains(&format!(
            "godel 0.0.9 (bbb2222) is already installed at {} and runs your daemon",
            served.display()
        )),
        "{said}"
    );
    assert_eq!(said.matches(SWITCH).count(), 1, "{said}");
    assert!(
        site.runs().is_empty() && !site.path("other").exists(),
        "{said}"
    );
}

#[test]
fn a_service_naming_no_executable_names_no_godel_in_use() {
    // A daemon whose binary is gone cannot be started again, so there is
    // nothing to keep: as a home with no service.
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&["claude"]);
    let dir = site.default_dir();
    site.service("Linux", &site.path("home/gone/godel"));
    let shown = site.install_at_terminal(&[("PATH", &site.search_path(&[&dir]))], &["y", "y"]);
    let said = &shown.shown;
    assert_eq!(shown.code, Some(0), "{said}");
    assert!(
        !said.contains("[y/N]") && !said.contains("already installed"),
        "{said}"
    );
    assert_eq!(site.runs(), ["install", "install claude"], "{said}");
}

#[test]
fn the_godel_just_installed_by_another_path_is_not_another() {
    use std::os::unix::fs::symlink;
    // The install folder a symlink, the service file naming the folder it
    // links to, as a resolved path is recorded.
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&["claude"]);
    let real = site.path("home/dotfiles/bin");
    std::fs::create_dir_all(&real).unwrap();
    let link = site.path("home/bin");
    symlink(&real, &link).unwrap();
    site.service("Linux", &real.join("godel"));
    let link_text = link.display().to_string();
    let shown = site.install_at_terminal(
        &[
            ("GODEL_INSTALL_DIR", &link_text),
            ("PATH", &site.search_path(&[&link])),
        ],
        &["y", "y"],
    );
    let said = &shown.shown;
    assert_eq!(shown.code, Some(0), "{said}");
    assert!(
        !said.contains("[y/N]") && !said.contains("already installed"),
        "{said}"
    );
    assert_eq!(site.runs(), ["install", "install claude"], "{said}");

    // A link first on PATH to the godel just installed.
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Darwin", "arm64", false);
    site.agents(&["claude"]);
    let dir = site.default_dir();
    let links = site.path("home/links");
    std::fs::create_dir_all(&links).unwrap();
    symlink(dir.join("godel"), links.join("godel")).unwrap();
    let shown =
        site.install_at_terminal(&[("PATH", &site.search_path(&[&links, &dir]))], &["y", "y"]);
    let said = &shown.shown;
    assert_eq!(shown.code, Some(0), "{said}");
    assert!(
        !said.contains("[y/N]") && !said.contains("already installed"),
        "{said}"
    );
    assert_eq!(site.runs(), ["install", "install claude"], "{said}");
}

#[test]
fn an_upgrade_restarts_the_daemon_though_an_older_godel_comes_first() {
    // The daemon's service runs the godel just replaced; an older one, as
    // cargo install's, comes first on PATH.
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Darwin", "arm64", false);
    site.agents(&["claude"]);
    let dir = site.default_dir();
    let cargo = site.path("home/.cargo/bin");
    let old = site.old_godel(&cargo, "godel 0.0.9 (abc1234)");
    site.service("Darwin", &dir.join("godel"));
    let path = site.search_path(&[&cargo, &dir]);
    // Enter takes each default: yes, so the daemon restarts on the new
    // build.
    let shown = site.install_at_terminal(&[("PATH", &path)], &["", ""]);
    let said = &shown.shown;
    assert_eq!(shown.code, Some(0), "{said}");
    assert!(!said.contains(SWITCH) && !said.contains("kept:"), "{said}");
    assert_eq!(site.runs(), ["install", "install claude"], "{said}");
    assert!(!site.path("other").exists(), "{said}");
    assert!(
        said.contains(&format!(
            "godel 0.0.9 (abc1234) is already installed at {} and comes first on your PATH",
            old.display()
        )),
        "{said}"
    );
    let after = said.split("Hook up claude?").nth(1).unwrap_or_default();
    assert!(
        after.contains(&format!("put {} before {}", dir.display(), cargo.display())),
        "{said}"
    );
    // GODEL_SETUP=all upgrades too: the daemon runs no other godel.
    std::fs::remove_file(site.path("runs")).unwrap();
    let out = site.install(&[("GODEL_SETUP", "all"), ("PATH", &path)]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(site.runs(), ["install", "install claude"]);
}

#[test]
fn another_godel_at_a_colour_terminal_is_named_short() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Darwin", "arm64", false);
    site.agents(&["claude"]);
    let dir = site.default_dir();
    let cargo = site.path("home/.cargo/bin");
    let old = site.old_godel(&cargo, "godel 0.0.9 (abc1234)");
    site.service("Darwin", &old);
    let path = site.search_path(&[&cargo, &dir]);
    let shown = site.install_at_terminal(&[("PATH", &path), ("TERM", "xterm-256color")], &[""]);
    let said = &shown.shown;
    assert_eq!(shown.code, Some(0), "{said}");
    assert!(said.contains('!') && said.contains('\u{1b}'), "{said}");
    assert!(
        said.contains("godel 0.0.9 (abc1234) is already installed at ~/.cargo/bin/godel, comes first on your PATH, and runs your daemon"),
        "{said}"
    );
    assert!(
        said.contains("put ~/.local/bin before ~/.cargo/bin on your PATH, or remove the old one (cargo uninstall godel)"),
        "{said}"
    );
    assert!(said.contains("kept:"), "{said}");
    // The commands to paste keep the whole path.
    assert!(
        said.contains(&format!("'{}' install ", dir.join("godel").display())),
        "{said}"
    );
    assert!(site.runs().is_empty(), "{said}");
}

#[test]
fn errors_are_coloured_only_where_standard_error_is_a_terminal() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&[]);
    site.fails("install");
    let vars = [("TERM", "xterm-256color"), ("GODEL_SETUP", "all")];
    // Standard error to a log: plain there, though the output is a
    // terminal and fancy.
    let shown = site.install_seated(Seat::ErrorElsewhere, &vars, &[]);
    assert_eq!(shown.code, Some(1), "{}{}", shown.shown, shown.elsewhere);
    assert!(shown.shown.contains('✓'), "{}", shown.shown);
    assert!(
        plain(&shown.elsewhere) && shown.elsewhere.contains("error: godel install failed"),
        "{}",
        shown.elsewhere
    );
    // Both a terminal: the error is coloured.
    let shown = site.install_at_terminal(&vars, &[]);
    assert!(shown.shown.contains("\u{1b}[31merror"), "{}", shown.shown);
}

#[test]
fn a_download_at_a_colour_terminal_keeps_to_its_own_line() {
    // A curl that warns of a retry, as a dead address makes it, then
    // fetches.
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.stub(
        "curl",
        "out=\nurl=\nwhile [ $# -gt 0 ]; do\n\
         case \"$1\" in -o) out=\"$2\"; shift ;; file://*) url=\"$1\" ;; esac\n\
         shift\ndone\n\
         echo 'Warning: Problem : timeout. Will retry in 1 seconds. 3 retries left.' >&2\n\
         sleep 0.3\n[ -e \"${url#file://}\" ] || exit 22\ncp \"${url#file://}\" \"$out\"",
    );
    let shown = site.install_at_terminal(&[("TERM", "xterm-256color")], &["n"]);
    let said = &shown.shown;
    assert_eq!(shown.code, Some(0), "{said}");
    // curl's words are kept for a failure, so no line of the step's is
    // pushed out of place, and the screen is never moved up over lines.
    assert!(!said.contains("Will retry"), "{said}");
    assert!(
        !said.contains("\u{1b}[2A") && !said.contains("\u{1b}[1A"),
        "{said}"
    );
    assert!(said.contains("downloading godel 0.1.0"), "{said}");
    assert!(said.contains("downloaded"), "{said}");
    // A failed download shows them.
    let site = Site::new();
    site.platform("Linux", "x86_64", false);
    site.stub(
        "curl",
        "echo 'Warning: Problem : timeout. Will retry in 1 seconds.' >&2\nexit 28",
    );
    let shown = site.install_at_terminal(&[("TERM", "xterm-256color")], &[]);
    assert_eq!(shown.code, Some(1), "{}", shown.shown);
    assert!(shown.shown.contains("Will retry"), "{}", shown.shown);
}

#[test]
fn a_colour_ending_names_the_new_godel_where_another_comes_first() {
    // The service runs `old`, or the godel just installed; `old` comes
    // first on PATH where `first`. Typed `answers`, the ending says to run
    // `godel` as it should be named.
    let ending = |runs_old: bool, first: bool, answers: &[&str]| {
        let site = Site::new();
        site.release("latest/download", "0.1.0");
        site.platform("Darwin", "arm64", false);
        site.agents(&["claude"]);
        let dir = site.default_dir();
        let cargo = site.path("home/.cargo/bin");
        let old = site.old_godel(&cargo, "godel 0.0.9 (abc1234)");
        site.service("Darwin", &if runs_old { old } else { dir.join("godel") });
        let path = if first {
            site.search_path(&[&cargo, &dir])
        } else {
            site.search_path(&[&dir])
        };
        let shown =
            site.install_at_terminal(&[("PATH", &path), ("TERM", "xterm-256color")], answers);
        assert_eq!(shown.code, Some(0), "{}", shown.shown);
        (format!("'{}'", dir.join("godel").display()), shown.shown)
    };
    // An upgrade, an older godel first on PATH: `godel` would run that one.
    let (new, said) = ending(false, true, &["", ""]);
    assert!(said.contains(&format!("run: \u{1b}[1m{new}")), "{said}");
    // So too a yes to switching from another godel's daemon.
    let (new, said) = ending(true, true, &["y", "y", "y"]);
    assert!(said.contains(&format!("run: \u{1b}[1m{new}")), "{said}");
    // With none first on PATH, `godel` is the new one.
    let (_, said) = ending(false, false, &["", ""]);
    assert!(said.contains("run: \u{1b}[1mgodel\u{1b}[0m"), "{said}");
}

#[test]
fn an_upgrade_set_up_later_says_the_daemon_runs_the_old_build() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.agents(&["claude"]);
    let dir = site.default_dir();
    site.service("Linux", &dir.join("godel"));
    let path = site.search_path(&[&dir]);
    let line = format!(
        "your daemon still runs the old build until you run '{}' install",
        dir.join("godel").display()
    );
    // No terminal, or none asked for.
    for setup in ["ask", "none"] {
        let out = site.install(&[("GODEL_SETUP", setup), ("PATH", &path)]);
        let said = text(&out.stdout);
        assert_eq!(out.status.code(), Some(0), "{setup}: {}", text(&out.stderr));
        assert_eq!(said.matches(&line).count(), 1, "{setup}: {said}");
        assert!(site.runs().is_empty(), "{setup}: {said}");
    }
    let shown = site.install_at_terminal(&[("GODEL_SETUP", "none"), ("PATH", &path)], &[]);
    assert!(shown.shown.contains(&line), "{}", shown.shown);
    // A first install has no daemon to name.
    std::fs::remove_dir_all(site.path("home/.config")).unwrap();
    let out = site.install(&[("GODEL_SETUP", "none"), ("PATH", &path)]);
    assert!(
        !text(&out.stdout).contains("still runs"),
        "{}",
        text(&out.stdout)
    );
}

/// `shown` without its escape codes.
fn unescaped(shown: &str) -> String {
    let mut out = String::new();
    let mut chars = shown.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // A CSI sequence ends at its first letter.
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[test]
fn a_download_line_is_cut_to_the_terminals_width() {
    let site = Site::new();
    site.release("latest/download", "0.1.0");
    site.platform("Linux", "x86_64", false);
    site.stub(
        "curl",
        "out=\nurl=\nwhile [ $# -gt 0 ]; do\n\
         case \"$1\" in -o) out=\"$2\"; shift ;; file://*) url=\"$1\" ;; esac\n\
         shift\ndone\nsleep 0.5\ncp \"${url#file://}\" \"$out\"",
    );
    let columns = 30;
    let shown = site.install_sized(
        Seat::Terminal,
        columns,
        &[("TERM", "xterm-256color"), ("GODEL_SETUP", "none")],
        &[],
    );
    assert_eq!(shown.code, Some(0), "{}", shown.shown);
    // Each rewrite of a step's line while it downloads.
    let counted: Vec<String> = shown
        .raw
        .split(['\r', '\n'])
        .filter(|line| line.starts_with("\u{1b}[K") && line.contains('·') && !line.contains('✓'))
        .map(unescaped)
        .collect();
    assert!(
        counted.iter().any(|line| line.contains("downloading")),
        "{counted:?}"
    );
    for line in &counted {
        assert!(
            line.chars().count() < usize::from(columns),
            "{line:?} of {counted:?}"
        );
    }
    // Finding the width prints nothing of its own.
    assert!(
        !shown.raw.contains(&format!("…{columns}")),
        "{:?}",
        shown.raw
    );
}
