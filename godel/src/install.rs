//! `godel install`: installs the daemon as the user's service, from the
//! templates in this binary, and starts it again; run again to upgrade.
//!
//! The flow runs over [`Host`], so every refusal and wait is tested against a
//! fake; [`System`] is the real one.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// The launchd agent's template.
const PLIST: &str = include_str!("../godel.plist");
/// The systemd unit's template.
const UNIT: &str = include_str!("../godel.service");
/// The service's name on both platforms.
const LABEL: &str = "godel";
/// Tries for the daemon to answer after the restart, `PAUSE` apart.
const TRIES: u32 = 20;
/// The pause between two tries of anything retried.
const PAUSE: Duration = Duration::from_millis(500);
/// Tries for launchd to take the agent.
const BOOTSTRAPS: u32 = 10;
/// Tries for launchd to let the old agent go.
const BOOTOUTS: u32 = 20;
/// How long one try of the daemon may take: a call has no deadline.
pub const PROBE: Duration = Duration::from_secs(2);

/// The platform's service manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    /// launchd, in the user's `gui/<uid>` domain.
    Macos,
    /// systemd, the user's manager.
    Linux,
}

impl Os {
    /// This build's platform.
    pub const fn this() -> Os {
        if cfg!(target_os = "macos") {
            Os::Macos
        } else {
            Os::Linux
        }
    }
}

/// What a command gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    /// Whether it exited 0.
    pub ok: bool,
    /// Its standard output.
    pub out: String,
    /// Its standard error, or why it could not run.
    pub err: String,
}

/// What one try of the daemon found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    /// The daemon answered, with this binary's build.
    Up,
    /// No answer, or another build's, or none within [`PROBE`]: why.
    Down(String),
}

/// What `godel install` reaches outside itself.
pub trait Host {
    /// Runs `program` with `args` and waits for it.
    fn run(&mut self, program: &str, args: &[&str]) -> Ran;
    /// The user's processes as `ps -o pid=,args=` prints them.
    fn processes(&mut self) -> String;
    /// An environment variable of this process.
    fn var(&self, name: &str) -> Option<String>;
    /// Whether `program` is found on this process's `PATH`.
    fn on_path(&self, program: &str) -> bool;
    /// Writes `text` to `path`, making its folder.
    fn write(&mut self, path: &Path, text: &str) -> Result<(), String>;
    /// Renames `from` over `to`.
    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String>;
    /// One try of the daemon, bounded by [`PROBE`].
    fn probe(&mut self) -> Probe;
    /// Waits.
    fn sleep(&mut self, pause: Duration);
}

/// What the install is of: this binary, for this user.
#[derive(Debug, Clone)]
pub struct Facts {
    /// The binary's path, as it was run: the service runs it.
    pub exe: PathBuf,
    /// The user's home.
    pub home: PathBuf,
}

/// How an install ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The service runs and its daemon answers with this build.
    Installed {
        /// What the user should know, none of it wrong.
        notes: Vec<String>,
        /// Where the daemon's errors go.
        logs: String,
    },
    /// Nothing was changed: why.
    Refused(String),
    /// Changes began and did not finish.
    Failed {
        /// Why.
        why: String,
        /// Whether the old daemon was stopped, so none may run now.
        stopped: bool,
    },
}

/// Installs and restarts the service; see the module's doc.
pub fn install(host: &mut impl Host, os: Os, facts: &Facts) -> Outcome {
    let preflight = match preflight(host, os) {
        Ok(found) => found,
        Err(why) => return Outcome::Refused(why),
    };
    let mut notes = preflight.notes;
    let restarted = match os {
        Os::Macos => macos(host, facts, &preflight.uid),
        Os::Linux => linux(host, facts, &preflight.user),
    };
    let logs = match restarted {
        Ok((logs, more)) => {
            notes.extend(more);
            logs
        }
        Err(failed) => return failed,
    };
    let mut last = String::new();
    for _ in 0..TRIES {
        match host.probe() {
            Probe::Up => {
                if let Some(bin) = facts.exe.parent()
                    && !on(host.var("PATH").as_deref(), bin)
                {
                    notes.push(format!(
                        "add {} to your PATH to run godel by name",
                        bin.display()
                    ));
                }
                return Outcome::Installed { notes, logs };
            }
            Probe::Down(why) => last = why,
        }
        host.sleep(PAUSE);
    }
    // The old daemon was stopped, and no new one answers.
    Outcome::Failed {
        why: format!("the daemon did not answer {TRIES} tries ({last}); see {logs}"),
        stopped: true,
    }
}

/// What preflight found, when it found nothing to refuse.
struct Preflight {
    uid: String,
    user: String,
    notes: Vec<String>,
}

fn preflight(host: &mut impl Host, os: Os) -> Result<Preflight, String> {
    let uid = word(host, &["-u"])?;
    let user = word(host, &["-un"])?;
    match os {
        Os::Macos => {
            // The launchd daemon has none, so it listens in ~/Library/Caches.
            if host.var("XDG_RUNTIME_DIR").is_some_and(|v| !v.is_empty()) {
                return Err(
                    "XDG_RUNTIME_DIR is set, so godel here would never reach its \
                     daemon; unset it in your shell profile, then run this again"
                        .into(),
                );
            }
        }
        Os::Linux => {
            for tool in ["systemctl", "systemd-run", "loginctl"] {
                if !host.on_path(tool) {
                    return Err(format!("godel on Linux needs systemd: {tool} is missing"));
                }
            }
            if !host.run("systemctl", &["--user", "show-environment"]).ok {
                return Err("no user systemd session to reach; log in as this user, \
                     then run this again"
                    .into());
            }
        }
    }
    let own = service_pid(host, os, &uid);
    let found = strays(&host.processes(), own);
    if !found.is_empty() {
        let pids: Vec<String> = found.iter().map(u32::to_string).collect();
        return Err(format!(
            "a godel daemon the service did not start is running (pid {}); stop it, \
             or let it end if it listens elsewhere as a test's does, then run this again",
            pids.join(" ")
        ));
    }
    let mut notes = Vec::new();
    if !host.on_path("claude") {
        notes.push(
            "claude is missing; godel's sessions run it: https://code.claude.com/docs".into(),
        );
    }
    Ok(Preflight { uid, user, notes })
}

/// One word `id` prints.
fn word(host: &mut impl Host, args: &[&str]) -> Result<String, String> {
    let ran = host.run("id", args);
    let word = ran.out.trim();
    if ran.ok && !word.is_empty() {
        Ok(word.to_owned())
    } else {
        Err(format!(
            "id {} gave nothing: {}",
            args.join(" "),
            ran.err.trim()
        ))
    }
}

fn service_pid(host: &mut impl Host, os: Os, uid: &str) -> Option<u32> {
    match os {
        Os::Macos => {
            let ran = host.run("launchctl", &["print", &format!("gui/{uid}/{LABEL}")]);
            ran.ok.then(|| launchd_pid(&ran.out)).flatten()
        }
        Os::Linux => {
            let ran = host.run(
                "systemctl",
                &["--user", "show", "-p", "MainPID", "--value", LABEL],
            );
            ran.ok.then(|| systemd_pid(&ran.out)).flatten()
        }
    }
}

type Restarted = Result<(String, Vec<String>), Outcome>;

fn failed(why: String, stopped: bool) -> Outcome {
    Outcome::Failed { why, stopped }
}

fn macos(host: &mut impl Host, facts: &Facts, uid: &str) -> Restarted {
    let plist = service_file(&facts.home, Os::Macos);
    let new = plist.with_extension("plist.new");
    let text = render(PLIST, &facts.exe, &facts.home, Escape::Xml);
    host.write(&new, &text).map_err(|e| failed(e, false))?;
    // Checked before the running daemon is stopped, so a bad one stops nothing.
    let lint = host.run("plutil", &["-lint", "-s", &path(&new)]);
    if !lint.ok {
        let why = format!(
            "the plist written for this home is not valid ({}): {}",
            lint.out.trim(),
            new.display()
        );
        return Err(failed(why, false));
    }
    host.rename(&new, &plist).map_err(|e| failed(e, false))?;
    let domain = format!("gui/{uid}");
    let job = format!("{domain}/{LABEL}");
    // Booting out and in again takes a changed plist as well as a new binary.
    let bootout = host.run("launchctl", &["bootout", &job]);
    let mut gone = false;
    for _ in 0..BOOTOUTS {
        if !host.run("launchctl", &["print", &job]).ok {
            gone = true;
            break;
        }
        host.sleep(PAUSE);
    }
    if !gone {
        // A bootout launchd took stops the daemon, however long it takes.
        let why = format!(
            "launchd would not let the old agent go: {job} is still loaded ({})",
            bootout.err.trim()
        );
        return Err(failed(why, bootout.ok));
    }
    // A job once disabled refuses to bootstrap.
    let enabled = host.run("launchctl", &["enable", &job]);
    if !enabled.ok {
        let why = format!("launchd would not enable {job}: {}", enabled.err.trim());
        return Err(failed(why, true));
    }
    let mut last = String::new();
    for _ in 0..BOOTSTRAPS {
        let ran = host.run("launchctl", &["bootstrap", &domain, &path(&plist)]);
        if ran.ok {
            let logs = path(&facts.home.join("Library/Logs/godel.log"));
            return Ok((logs, Vec::new()));
        }
        last = ran.err.trim().to_owned();
        host.sleep(PAUSE);
    }
    let why = format!("launchd did not take {}: {last}", plist.display());
    Err(failed(why, true))
}

fn linux(host: &mut impl Host, facts: &Facts, user: &str) -> Restarted {
    let unit = service_file(&facts.home, Os::Linux);
    let text = render(UNIT, &facts.exe, &facts.home, Escape::Systemd);
    host.write(&unit, &text).map_err(|e| failed(e, false))?;
    for (args, stops) in [
        (&["--user", "daemon-reload"][..], false),
        (&["--user", "enable", LABEL], false),
        (&["--user", "restart", LABEL], true),
    ] {
        let ran = host.run("systemctl", args);
        if !ran.ok {
            let why = format!("systemctl {} failed: {}", args.join(" "), ran.err.trim());
            return Err(failed(why, stops));
        }
    }
    let mut notes = Vec::new();
    // Without it, logging out ends every process godel runs.
    if !host.run("loginctl", &["enable-linger", user]).ok {
        notes.push("lingering is off, so logging out stops every process godel runs".into());
    }
    Ok(("journalctl --user -u godel".into(), notes))
}

fn path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Whether `dir` is one of the folders in `path`.
fn on(path: Option<&str>, dir: &Path) -> bool {
    path.is_some_and(|path| path.split(':').any(|d| Path::new(d) == dir))
}

/// How a filled value is written into its template.
#[derive(Debug, Clone, Copy)]
enum Escape {
    /// A plist's XML text.
    Xml,
    /// A systemd unit's quoted value.
    Systemd,
}

/// `value` as `how` writes it. systemd expands `$` in neither place a value
/// goes: the program's path, which may not be a variable, and Environment=.
fn escape(value: &str, how: Escape) -> String {
    match how {
        Escape::Xml => value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;"),
        Escape::Systemd => value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%"),
    }
}

/// The template with the binary's path, its folder and the home filled in.
fn render(template: &str, exe: &Path, home: &Path, how: Escape) -> String {
    let bin = exe.parent().unwrap_or(Path::new("/"));
    template
        .replace("@GODEL@", &escape(&path(exe), how))
        .replace("@BIN@", &escape(&path(bin), how))
        .replace("@HOME@", &escape(&path(home), how))
}

/// The service file `godel install` writes in `home` on `os`, and how its
/// values are written.
pub fn service_file(home: &Path, os: Os) -> PathBuf {
    match os {
        Os::Macos => home.join("Library/LaunchAgents/godel.plist"),
        Os::Linux => home.join(".config/systemd/user/godel.service"),
    }
}

/// The binary the service in `home` runs, read back from the file `godel
/// install` wrote there; none where there is no such file or it names none.
pub fn served(home: &Path, os: Os) -> Option<PathBuf> {
    let how = match os {
        Os::Macos => Escape::Xml,
        Os::Linux => Escape::Systemd,
    };
    read_exe(&std::fs::read_to_string(service_file(home, os)).ok()?, how)
}

/// The binary's path in a filled template, `render` undone.
fn read_exe(text: &str, how: Escape) -> Option<PathBuf> {
    let raw = match how {
        Escape::Xml => {
            let (_, args) = text.split_once("<key>ProgramArguments</key>")?;
            let (_, first) = args.split_once("<string>")?;
            let (value, _) = first.split_once("</string>")?;
            value
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&amp;", "&")
        }
        Escape::Systemd => {
            let line = text
                .lines()
                .find_map(|line| line.strip_prefix("ExecStart=\""))?;
            let mut value = String::new();
            let mut chars = line.chars();
            loop {
                match chars.next()? {
                    '"' => break,
                    '\\' => value.push(chars.next()?),
                    '%' => {
                        chars.next().filter(|c| *c == '%')?;
                        value.push('%');
                    }
                    c => value.push(c),
                }
            }
            value
        }
    };
    (!raw.is_empty()).then(|| PathBuf::from(raw))
}

/// The path the service runs for a binary run as `exe`: without `.` and
/// `..`, and no link followed, so a link such as Homebrew's stays the link;
/// resolved whole when dropping a `..` after a link would name another file.
pub fn exe_path(exe: &Path) -> PathBuf {
    use std::os::unix::fs::MetadataExt as _;
    let same = |a: &Path, b: &Path| match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    };
    let plain = normal(exe);
    if same(&plain, exe) {
        plain
    } else {
        std::fs::canonicalize(exe).unwrap_or_else(|_| exe.to_owned())
    }
}

/// This binary's path as the commands godel installs name it: [`exe_path`] of
/// the running binary.
pub fn own_exe() -> std::io::Result<String> {
    let exe = std::env::current_exe()?;
    Ok(exe_path(&exe).to_string_lossy().into_owned())
}

/// `path` without `.` and `..`, read as written.
fn normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The pid of every `godel daemon` in `table` that is not `own`: any build,
/// at any path. A holder is `godel` with no word after it, so it is no daemon.
fn strays(table: &str, own: Option<u32>) -> Vec<u32> {
    table
        .lines()
        .filter_map(|line| {
            let (pid, args) = line.trim_start().split_once(char::is_whitespace)?;
            let pid: u32 = pid.parse().ok()?;
            let program = args.trim().strip_suffix(" daemon")?;
            let named = program == "godel"
                || (program.ends_with("/godel")
                    && (program.starts_with('/') || !program.contains(' ')));
            (named && Some(pid) != own).then_some(pid)
        })
        .collect()
}

/// The running pid in `launchctl print`'s output: the job's own line, at one
/// tab, not a nested one.
fn launchd_pid(print: &str) -> Option<u32> {
    print
        .lines()
        .find_map(|line| line.strip_prefix("\tpid = ")?.trim().parse().ok())
}

/// `systemctl show -p MainPID --value`'s pid; 0 is none.
fn systemd_pid(shown: &str) -> Option<u32> {
    shown.trim().parse().ok().filter(|pid| *pid != 0)
}

/// The real host.
pub struct System<'a> {
    runtime: &'a tokio::runtime::Runtime,
    build: wire::Build,
}

impl<'a> System<'a> {
    /// The host this binary of `build` runs on.
    pub fn new(runtime: &'a tokio::runtime::Runtime, build: wire::Build) -> System<'a> {
        System { runtime, build }
    }
}

/// Where a program is run from: absolute on macOS, where they never move.
fn program(name: &str) -> &str {
    if cfg!(target_os = "macos") {
        match name {
            "launchctl" => "/bin/launchctl",
            "plutil" => "/usr/bin/plutil",
            "ps" => "/bin/ps",
            "id" => "/usr/bin/id",
            other => other,
        }
    } else {
        name
    }
}

impl Host for System<'_> {
    fn run(&mut self, name: &str, args: &[&str]) -> Ran {
        match std::process::Command::new(program(name))
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
        {
            Ok(out) => Ran {
                ok: out.status.success(),
                out: String::from_utf8_lossy(&out.stdout).into_owned(),
                err: String::from_utf8_lossy(&out.stderr).into_owned(),
            },
            Err(e) => Ran {
                ok: false,
                out: String::new(),
                err: format!("{name} cannot be run: {e}"),
            },
        }
    }

    fn processes(&mut self) -> String {
        let uid = self.run("id", &["-u"]).out.trim().to_owned();
        self.run("ps", &["-U", &uid, "-o", "pid=,args="]).out
    }

    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn on_path(&self, name: &str) -> bool {
        std::env::var_os("PATH")
            .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
    }

    fn write(&mut self, path: &Path, text: &str) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        std::fs::rename(from, to).map_err(|e| format!("{}: {e}", to.display()))
    }

    fn probe(&mut self) -> Probe {
        match wire_rpc_socket::socket_path("mux") {
            Ok(socket) => probe_at(self.runtime, &socket, &self.build),
            Err(e) => Probe::Down(format!("no runtime directory: {e}")),
        }
    }

    fn sleep(&mut self, pause: Duration) {
        std::thread::sleep(pause);
    }
}

/// One try of the daemon at `socket`: only the `build` call, which declares
/// nothing in the hub, bounded by [`PROBE`].
fn probe_at(runtime: &tokio::runtime::Runtime, socket: &Path, build: &wire::Build) -> Probe {
    let tried = runtime.block_on(async {
        let connect = wire_rpc_socket::Client::connect(socket, build, wire::Path::root());
        tokio::time::timeout(PROBE, connect).await
    });
    match tried {
        Ok(Ok(_)) => Probe::Up,
        Ok(Err(e)) => Probe::Down(e.to_string()),
        Err(_) => Probe::Down(format!("no answer within {} s", PROBE.as_secs())),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::{HashMap, VecDeque};

    use super::*;

    const JOB: &str = "gui/501/godel";

    /// A host that answers from a script and logs what it was asked.
    #[derive(Default)]
    struct Fake {
        /// Answers per command line, the last one repeated.
        answers: HashMap<String, VecDeque<Ran>>,
        vars: HashMap<String, String>,
        missing: Vec<String>,
        table: VecDeque<String>,
        probes: VecDeque<Probe>,
        written: HashMap<PathBuf, String>,
        log: Vec<String>,
        /// How many prints still find the agent once it is booted out.
        slow_bootout: u32,
    }

    fn ok(out: &str) -> Ran {
        Ran {
            ok: true,
            out: out.into(),
            err: String::new(),
        }
    }

    fn no(err: &str) -> Ran {
        Ran {
            ok: false,
            out: String::new(),
            err: err.into(),
        }
    }

    impl Fake {
        fn new(os: Os) -> Fake {
            let mut fake = Fake::default();
            fake.answer("id -u", ok("501\n"));
            fake.answer("id -un", ok("me\n"));
            fake.vars
                .insert("PATH".into(), "/h/.cargo/bin:/usr/bin".into());
            if os == Os::Macos {
                // Loaded and running until booted out.
                fake.answer(&format!("launchctl print {JOB}"), ok("\tpid = 77\n"));
            } else {
                fake.answer("systemctl --user show -p MainPID --value godel", ok("77\n"));
            }
            fake.table
                .push_back("77 /h/.cargo/bin/godel daemon\n".into());
            fake.probes.push_back(Probe::Up);
            fake
        }

        fn answer(&mut self, line: &str, ran: Ran) {
            self.answers.entry(line.into()).or_default().push_back(ran);
        }

        fn ran(&self, line: &str) -> bool {
            self.log.iter().any(|l| l == line)
        }
    }

    impl Host for Fake {
        fn run(&mut self, program: &str, args: &[&str]) -> Ran {
            let line = format!("{program} {}", args.join(" "));
            self.log.push(line.clone());
            if line.starts_with("launchctl bootout") {
                // Gone once booted out, after `slow_bootout` more prints.
                let left = self.slow_bootout.min(1000) as usize;
                let mut prints: VecDeque<Ran> =
                    std::iter::repeat_n(ok("\tpid = 77\n"), left).collect();
                if self.slow_bootout != u32::MAX {
                    prints.push_back(no("gone"));
                }
                self.answers
                    .insert(format!("launchctl print {JOB}"), prints);
            }
            match self.answers.get_mut(&line) {
                Some(queue) if queue.len() > 1 => queue.pop_front().unwrap(),
                Some(queue) => queue.front().cloned().unwrap(),
                None => ok(""),
            }
        }

        fn processes(&mut self) -> String {
            if self.table.len() > 1 {
                self.table.pop_front().unwrap()
            } else {
                self.table.front().cloned().unwrap_or_default()
            }
        }

        fn var(&self, name: &str) -> Option<String> {
            self.vars.get(name).cloned()
        }

        fn on_path(&self, program: &str) -> bool {
            !self.missing.iter().any(|m| m == program)
        }

        fn write(&mut self, path: &Path, text: &str) -> Result<(), String> {
            self.log.push(format!("write {}", path.display()));
            self.written.insert(path.to_owned(), text.into());
            Ok(())
        }

        fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
            self.log.push(format!("rename {}", to.display()));
            let text = self.written.remove(from).unwrap();
            self.written.insert(to.to_owned(), text);
            Ok(())
        }

        fn probe(&mut self) -> Probe {
            self.log.push("probe".into());
            if self.probes.len() > 1 {
                self.probes.pop_front().unwrap()
            } else {
                self.probes.front().cloned().unwrap()
            }
        }

        fn sleep(&mut self, _: Duration) {}
    }

    fn facts() -> Facts {
        Facts {
            exe: "/h/.cargo/bin/godel".into(),
            home: "/h".into(),
        }
    }

    fn stopped(outcome: &Outcome) -> bool {
        matches!(outcome, Outcome::Failed { stopped: true, .. })
    }

    fn why(outcome: &Outcome) -> String {
        match outcome {
            Outcome::Refused(why) | Outcome::Failed { why, .. } => why.clone(),
            Outcome::Installed { .. } => String::new(),
        }
    }

    #[test]
    fn a_clean_install_on_macos_restarts_the_agent() {
        let mut host = Fake::new(Os::Macos);
        let outcome = install(&mut host, Os::Macos, &facts());
        assert!(matches!(outcome, Outcome::Installed { .. }), "{outcome:?}");
        let plist = host
            .written
            .get(Path::new("/h/Library/LaunchAgents/godel.plist"));
        assert!(
            plist
                .unwrap()
                .contains("<string>/h/.cargo/bin/godel</string>")
        );
        let order: Vec<&str> = host
            .log
            .iter()
            .map(String::as_str)
            .filter(|l| {
                l.starts_with("plutil") || l.starts_with("launchctl b") || l.starts_with("rename")
            })
            .collect();
        assert_eq!(
            order,
            [
                "plutil -lint -s /h/Library/LaunchAgents/godel.plist.new",
                "rename /h/Library/LaunchAgents/godel.plist",
                "launchctl bootout gui/501/godel",
                "launchctl bootstrap gui/501 /h/Library/LaunchAgents/godel.plist",
            ]
        );
    }

    #[test]
    fn a_clean_install_on_linux_restarts_the_unit() {
        let mut host = Fake::new(Os::Linux);
        let outcome = install(&mut host, Os::Linux, &facts());
        assert!(matches!(outcome, Outcome::Installed { .. }), "{outcome:?}");
        let unit = host
            .written
            .get(Path::new("/h/.config/systemd/user/godel.service"));
        assert!(
            unit.unwrap()
                .contains("ExecStart=\"/h/.cargo/bin/godel\" daemon")
        );
        for line in [
            "systemctl --user daemon-reload",
            "systemctl --user enable godel",
            "systemctl --user restart godel",
            "loginctl enable-linger me",
        ] {
            assert!(host.ran(line), "{line}: {:?}", host.log);
        }
    }

    #[test]
    fn a_stray_daemon_is_refused_before_anything_changes() {
        for os in [Os::Macos, Os::Linux] {
            let mut host = Fake::new(os);
            host.table = VecDeque::from([
                "77 /h/.cargo/bin/godel daemon\n90 /h/repo/target/debug/godel daemon\n".to_owned(),
            ]);
            let outcome = install(&mut host, os, &facts());
            assert!(matches!(outcome, Outcome::Refused(_)), "{outcome:?}");
            assert!(why(&outcome).contains("pid 90"), "{outcome:?}");
            assert!(host.written.is_empty());
            assert!(
                !host
                    .log
                    .iter()
                    .any(|l| l.contains("bootout") || l.contains("restart"))
            );
        }
    }

    #[test]
    fn xdg_runtime_dir_on_macos_is_refused() {
        let mut host = Fake::new(Os::Macos);
        host.vars.insert("XDG_RUNTIME_DIR".into(), "/tmp/x".into());
        let outcome = install(&mut host, Os::Macos, &facts());
        assert!(why(&outcome).contains("XDG_RUNTIME_DIR"), "{outcome:?}");
        assert!(matches!(outcome, Outcome::Refused(_)));
        assert!(host.written.is_empty());
    }

    #[test]
    fn linux_without_a_user_systemd_is_refused() {
        let mut host = Fake::new(Os::Linux);
        host.answer(
            "systemctl --user show-environment",
            no("Failed to connect to bus"),
        );
        let outcome = install(&mut host, Os::Linux, &facts());
        assert!(why(&outcome).contains("no user systemd"), "{outcome:?}");
        let mut host = Fake::new(Os::Linux);
        host.missing.push("systemd-run".into());
        let outcome = install(&mut host, Os::Linux, &facts());
        assert!(
            why(&outcome).contains("systemd-run is missing"),
            "{outcome:?}"
        );
    }

    #[test]
    fn a_bad_plist_stops_nothing() {
        let mut host = Fake::new(Os::Macos);
        host.answer(
            "plutil -lint -s /h/Library/LaunchAgents/godel.plist.new",
            Ran {
                ok: false,
                out: "not valid".into(),
                err: String::new(),
            },
        );
        let outcome = install(&mut host, Os::Macos, &facts());
        assert!(
            matches!(outcome, Outcome::Failed { stopped: false, .. }),
            "{outcome:?}"
        );
        assert!(!host.log.iter().any(|l| l.contains("bootout")));
        assert!(!host.log.iter().any(|l| l.starts_with("rename")));
    }

    #[test]
    fn a_bootstrap_that_never_takes_says_the_daemon_is_stopped() {
        let mut host = Fake::new(Os::Macos);
        let line = "launchctl bootstrap gui/501 /h/Library/LaunchAgents/godel.plist";
        host.answer(line, no("Bootstrap failed: 5: Input/output error"));
        let outcome = install(&mut host, Os::Macos, &facts());
        assert!(stopped(&outcome), "{outcome:?}");
        assert!(why(&outcome).contains("Input/output error"), "{outcome:?}");
        let tries = host.log.iter().filter(|l| *l == line).count();
        assert_eq!(tries, BOOTSTRAPS as usize);
    }

    #[test]
    fn the_old_agent_is_gone_before_the_new_one_is_taken() {
        let mut host = Fake::new(Os::Macos);
        host.slow_bootout = 3;
        let outcome = install(&mut host, Os::Macos, &facts());
        assert!(matches!(outcome, Outcome::Installed { .. }), "{outcome:?}");
        let print = format!("launchctl print {JOB}");
        let at = |start: &str| host.log.iter().position(|l| l.starts_with(start)).unwrap();
        let (bootout, bootstrap) = (at("launchctl bootout"), at("launchctl bootstrap"));
        let prints = host.log[bootout..bootstrap]
            .iter()
            .filter(|l| **l == print)
            .count();
        assert_eq!(prints, 4, "{:?}", host.log);
    }

    #[test]
    fn an_old_agent_that_never_goes_is_not_booted_in_again() {
        // Booted out, but launchd still has it: it is stopping all the same.
        let mut host = Fake::new(Os::Macos);
        host.slow_bootout = u32::MAX;
        let outcome = install(&mut host, Os::Macos, &facts());
        assert!(stopped(&outcome), "{outcome:?}");
        assert!(why(&outcome).contains("would not let the old agent go"));
        // A bootout launchd refused stopped nothing.
        let mut refused = Fake::new(Os::Macos);
        refused.slow_bootout = u32::MAX;
        refused.answer(
            &format!("launchctl bootout {JOB}"),
            no("Operation not permitted"),
        );
        let outcome = install(&mut refused, Os::Macos, &facts());
        assert!(
            matches!(outcome, Outcome::Failed { stopped: false, .. }),
            "{outcome:?}"
        );
        assert!(
            why(&outcome).contains("Operation not permitted"),
            "{outcome:?}"
        );
        assert!(!host.log.iter().any(|l| l.starts_with("launchctl enable")));
        assert!(
            !host
                .log
                .iter()
                .any(|l| l.starts_with("launchctl bootstrap"))
        );
    }

    #[test]
    fn a_bootstrap_that_takes_on_a_later_try_goes_on() {
        let mut host = Fake::new(Os::Macos);
        let line = "launchctl bootstrap gui/501 /h/Library/LaunchAgents/godel.plist";
        host.answer(line, no("Bootstrap failed: 5: Input/output error"));
        host.answer(line, ok(""));
        let outcome = install(&mut host, Os::Macos, &facts());
        assert!(matches!(outcome, Outcome::Installed { .. }), "{outcome:?}");
    }

    #[test]
    fn a_failed_restart_on_linux_says_the_daemon_is_stopped() {
        let mut host = Fake::new(Os::Linux);
        host.answer("systemctl --user restart godel", no("Job failed"));
        let outcome = install(&mut host, Os::Linux, &facts());
        assert!(stopped(&outcome), "{outcome:?}");
        let mut host = Fake::new(Os::Linux);
        host.answer("systemctl --user daemon-reload", no("Access denied"));
        let outcome = install(&mut host, Os::Linux, &facts());
        assert!(
            matches!(outcome, Outcome::Failed { stopped: false, .. }),
            "{outcome:?}"
        );
    }

    #[test]
    fn a_daemon_of_another_build_is_not_an_answer() {
        let mut host = Fake::new(Os::Macos);
        host.probes = VecDeque::from([Probe::Down("the daemon runs build 1-2.3".into())]);
        let outcome = install(&mut host, Os::Macos, &facts());
        assert!(stopped(&outcome), "{outcome:?}");
        assert!(why(&outcome).contains("build 1-2.3"), "{outcome:?}");
        assert!(
            why(&outcome).contains("Library/Logs/godel.log"),
            "{outcome:?}"
        );
        let probes = host.log.iter().filter(|l| *l == "probe").count();
        assert_eq!(probes, TRIES as usize);
    }

    #[test]
    fn a_daemon_that_comes_up_late_is_waited_for() {
        let mut host = Fake::new(Os::Linux);
        host.probes = VecDeque::from([
            Probe::Down("no daemon to reach".into()),
            Probe::Down("no answer within 2 s".into()),
            Probe::Up,
        ]);
        let outcome = install(&mut host, Os::Linux, &facts());
        assert!(matches!(outcome, Outcome::Installed { .. }), "{outcome:?}");
    }

    #[test]
    fn notes_say_what_is_missing() {
        let mut host = Fake::new(Os::Linux);
        host.missing.push("claude".into());
        host.answer("loginctl enable-linger me", no("Access denied"));
        host.vars.insert("PATH".into(), "/usr/bin".into());
        let Outcome::Installed { notes, logs } = install(&mut host, Os::Linux, &facts()) else {
            panic!("not installed");
        };
        let all = notes.join("\n");
        assert!(all.contains("claude is missing"), "{all}");
        assert!(all.contains("lingering is off"), "{all}");
        assert!(all.contains("add /h/.cargo/bin to your PATH"), "{all}");
        assert_eq!(logs, "journalctl --user -u godel");
    }

    #[test]
    fn templates_run_this_binary_wherever_it_lives() {
        let exe = Path::new("/opt/homebrew/bin/godel");
        let plist = render(PLIST, exe, Path::new("/Users/a"), Escape::Xml);
        assert!(
            plist.contains("<string>/opt/homebrew/bin/godel</string>"),
            "{plist}"
        );
        assert!(
            plist.contains("<string>/opt/homebrew/bin:/Users/a/.local/bin:"),
            "{plist}"
        );
        assert!(plist.contains("<string>/Users/a/Library/Logs/godel.log</string>"));
        let unit = render(UNIT, exe, Path::new("/home/a"), Escape::Systemd);
        assert!(
            unit.contains("ExecStart=\"/opt/homebrew/bin/godel\" daemon"),
            "{unit}"
        );
        assert!(
            unit.contains("Environment=\"PATH=/opt/homebrew/bin:%h/.local/bin:"),
            "{unit}"
        );
        for text in [&plist, &unit] {
            assert!(
                !text.contains("@GODEL@") && !text.contains("@BIN@"),
                "{text}"
            );
            assert!(!text.contains("@HOME@"), "{text}");
        }
    }

    #[test]
    fn templates_keep_odd_paths_whole() {
        let exe = Path::new("/Users/a & b/100%/$x/godel");
        let plist = render(PLIST, exe, Path::new("/Users/a & b"), Escape::Xml);
        assert!(
            plist.contains("<string>/Users/a &amp; b/100%/$x/godel</string>"),
            "{plist}"
        );
        let unit = render(UNIT, exe, Path::new("/home/a"), Escape::Systemd);
        assert!(
            unit.contains("ExecStart=\"/Users/a & b/100%%/$x/godel\" daemon"),
            "{unit}"
        );
        // Neither the program's path nor Environment= expands `$`.
        assert!(unit.contains("PATH=/Users/a & b/100%%/$x:"), "{unit}");
    }

    #[test]
    fn a_daemon_that_never_answers_is_given_up_on() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let socket = dir.path().join("mux.sock");
        let build = wire::Build("this".into());
        let down = probe_at(&runtime, &socket, &build);
        assert!(
            matches!(&down, Probe::Down(why) if why.contains("no daemon")),
            "{down:?}"
        );
        // Accepted by the kernel, never read, never answered.
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let started = std::time::Instant::now();
        let hung = probe_at(&runtime, &socket, &build);
        assert_eq!(hung, Probe::Down("no answer within 2 s".into()));
        assert!(started.elapsed() < PROBE + Duration::from_secs(1));
    }

    #[test]
    fn a_path_run_with_dots_is_written_without_them() {
        assert_eq!(
            normal(Path::new("/x/sub/../bin/./godel")),
            Path::new("/x/bin/godel")
        );
        let plain = Path::new("/opt/homebrew/bin/godel");
        assert_eq!(normal(plain), plain);
    }

    #[test]
    fn a_path_through_a_link_and_dots_names_the_same_file() {
        // `link/..` is `real`, not the folder holding `link`.
        let dir = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let base = dir.path();
        std::fs::create_dir_all(base.join("real/sub")).unwrap();
        std::fs::write(base.join("real/godel"), "the binary").unwrap();
        std::fs::write(base.join("godel"), "another binary").unwrap();
        std::os::unix::fs::symlink(base.join("real/sub"), base.join("link")).unwrap();
        let run = base.join("link/../godel");
        let written = exe_path(&run);
        assert_eq!(std::fs::read(&written).unwrap(), b"the binary");
        // Without a link, the dots go and nothing is resolved.
        let plain = base.join("real/sub/../godel");
        assert_eq!(exe_path(&plain), base.join("real/godel"));
    }

    #[test]
    fn templates_name_no_placeholder_outside_their_values() {
        for template in [PLIST, UNIT] {
            for line in template.lines().filter(|l| l.contains('@')) {
                let value = line.contains("<string>")
                    || line.starts_with("ExecStart=")
                    || line.starts_with("Environment=");
                assert!(value, "a placeholder outside a value: {line}");
            }
        }
    }

    #[test]
    fn strays_are_daemons_of_any_build_but_the_services() {
        let table = "\
  77 /h/.cargo/bin/godel daemon
  90 /h/repo/target/debug/godel daemon
  91 godel daemon
  92 ./target/debug/godel daemon
  93 /Users/a b/bin/godel daemon
  94 /h/.cargo/bin/godel
  95 /h/.cargo/bin/godel daemon now
  96 xgodel daemon
  97 vim godel daemon
  98 /bin/zsh -c godel hub latest /x
  99 vim x/godel daemon
";
        assert_eq!(strays(table, Some(77)), [90, 91, 92, 93]);
        assert_eq!(strays(table, None), [77, 90, 91, 92, 93]);
        assert!(strays("", None).is_empty());
    }

    #[test]
    fn a_service_file_names_the_binary_it_runs() {
        for exe in [
            "/h/.cargo/bin/godel",
            "/Users/a & b/100%/$x/<odd>/godel",
            "/p/\"quoted\"/back\\slash/godel",
        ] {
            for (template, how) in [(PLIST, Escape::Xml), (UNIT, Escape::Systemd)] {
                let text = render(template, Path::new(exe), Path::new("/h"), how);
                assert_eq!(read_exe(&text, how), Some(PathBuf::from(exe)), "{text}");
            }
        }
        for how in [Escape::Xml, Escape::Systemd] {
            assert_eq!(read_exe("", how), None);
            assert_eq!(read_exe("not a service file", how), None);
        }
    }

    #[test]
    fn the_served_binary_is_read_from_the_home_it_was_written_in() {
        let home = tempfile::tempdir().unwrap();
        for os in [Os::Macos, Os::Linux] {
            assert_eq!(served(home.path(), os), None);
        }
        let exe = Path::new("/h/.cargo/bin/godel");
        for (os, file, template, how) in [
            (
                Os::Macos,
                "Library/LaunchAgents/godel.plist",
                PLIST,
                Escape::Xml,
            ),
            (
                Os::Linux,
                ".config/systemd/user/godel.service",
                UNIT,
                Escape::Systemd,
            ),
        ] {
            let at = home.path().join(file);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(&at, render(template, exe, home.path(), how)).unwrap();
            assert_eq!(served(home.path(), os), Some(exe.to_owned()));
        }
    }

    #[test]
    fn the_services_pid_is_read_from_its_manager() {
        let print = "gui/501/godel = {\n\tactive count = 1\n\tstate = running\n\tpid = 5980\n\tendpoints = {\n\t\tpid = 1\n\t}\n}\n";
        assert_eq!(launchd_pid(print), Some(5980));
        assert_eq!(
            launchd_pid("gui/501/godel = {\n\tstate = waiting\n}\n"),
            None
        );
        assert_eq!(systemd_pid("1234\n"), Some(1234));
        assert_eq!(systemd_pid("0\n"), None);
        assert_eq!(systemd_pid(""), None);
    }
}
