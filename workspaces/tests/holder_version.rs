//! The holder's calls and files are pinned to their version: a change to
//! either without a new version, or a new version without a change, fails
//! here.

use workspaces::calls::{HOLDER_BUILD, holder_describe};

#[test]
fn holder_calls_match_their_version() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let pinned: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .filter_map(|name| name.strip_suffix(".describe.json").map(str::to_owned))
        .collect();
    assert_eq!(
        pinned,
        [HOLDER_BUILD],
        "one pinned description, named by the holder's version"
    );
    let file = dir.join(format!("{HOLDER_BUILD}.describe.json"));
    let committed = std::fs::read_to_string(&file).unwrap();
    assert_eq!(
        serde_json::to_string(&holder_describe()).unwrap(),
        committed.trim_end(),
        "the holder's calls changed without a new version"
    );
}

/// What a daemon finds its holders by is part of the holder version too: a
/// build that changed it beside the same version would find no running
/// holder, show each one saved, and stop it on the run that follows.
#[tokio::test]
async fn holder_files_match_their_version() {
    use workspaces::Slot;
    use workspaces::ports::{HolderSide, Holders};
    use workspaces_holders_socket::{DAEMON_LOCK, Files, HolderSocket, HolderSockets};

    assert_eq!(
        HOLDER_BUILD, "holder-1",
        "a new version: pin its files here"
    );
    let path = wire::Path::parse("/a/b").unwrap();
    let slot = Slot::of(std::path::Path::new("/run/user/1000/godel"), &path);
    // FNV-1a 128 of b"/run/user/1000/godel\0/a/b".
    assert_eq!(slot.as_str(), "82aaab1dcfa6515d244c1ee4fac43b16");

    let dir = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
    let runtime = dir.path();
    let slot = Slot::of(runtime, &path);
    let (name, holders) = (slot.as_str(), runtime.join("holders"));
    assert_eq!(
        Files::of(&slot, runtime),
        Files {
            lock: holders.join(format!("{name}.lock")),
            socket: holders.join(format!("{name}.sock")),
        }
    );
    #[cfg(target_os = "linux")]
    assert_eq!(
        workspaces_scope_systemd::unit(&slot),
        format!("godel-{name}.scope")
    );
    #[cfg(target_os = "macos")]
    {
        let file = workspaces_scope_macos::scope_file(runtime, &slot);
        assert_eq!(file, holders.join(format!("{name}.scope")));
        // The scope file records the holder's pid, then its start as `ps`
        // prints it in UTC, each on a line.
        let pid = std::process::id();
        workspaces_scope_macos::record(runtime, &slot, pid).unwrap();
        let start = std::process::Command::new("/bin/ps")
            .args(["-o", "lstart=", "-p", &pid.to_string()])
            .env("TZ", "UTC0")
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        let start = String::from_utf8_lossy(&start.stdout).trim().to_owned();
        assert_eq!(
            std::fs::read_to_string(file).unwrap(),
            format!("{pid}\n{start}\n")
        );
    }

    HolderSockets::new(runtime.to_owned())
        .lock_daemon()
        .await
        .unwrap();
    assert_eq!(DAEMON_LOCK, "server.lock");
    assert!(runtime.join("server.lock").is_file());

    // The lock file records the path as text, and nothing else.
    let lock = Files::of(&slot, runtime).lock;
    std::fs::write(&lock, "a longer record than the path").unwrap();
    HolderSocket::new(runtime.to_owned())
        .record(&slot, &path)
        .unwrap();
    assert_eq!(std::fs::read_to_string(&lock).unwrap(), "/a/b");
}
