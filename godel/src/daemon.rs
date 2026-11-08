//! `godel daemon`: hub, workspaces and mux in one process, each with its
//! adapters, its own server and its own socket.

use std::fs::Permissions;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, anyhow, bail};
use hub::Hub;
use hub_clock_system::SystemClock;
use hub_datastore_sqlite::Sqlite;
use hub_live_tokio::Broadcast;
use mux_views_hub::HubViews;
use tokio::net::{UnixListener, UnixStream};
use wire::Build;
use wire_rpc_socket::socket_path;
use workspaces::{Daemon, DaemonConfig, Folder, GRACE, Slot};
use workspaces_holders_socket::HolderSockets;
use workspaces_ids_urandom::Urandom;
#[cfg(target_os = "macos")]
use workspaces_scope_macos::{MacScopeConfig, MacScopes};
#[cfg(target_os = "linux")]
use workspaces_scope_systemd::{ScopeConfig, SystemdScopes};
use workspaces_tree_hub::HubTree;

/// The slice every process runs in.
#[cfg(target_os = "linux")]
const SLICE: &str = "godel";

/// The longest path a Unix socket takes, its closing NUL left out: 108
/// bytes on Linux ([unix(7)](https://man7.org/linux/man-pages/man7/unix.7.html)),
/// 104 on macOS ([unix(4)](https://keith.github.io/xcode-man-pages/unix.4.html)).
#[cfg(target_os = "linux")]
const SOCKET_MAX: usize = 107;
#[cfg(target_os = "macos")]
const SOCKET_MAX: usize = 103;

/// Runs every part until one stops; the service starts them all again.
pub async fn run(build: Build) -> anyhow::Result<()> {
    let hub_socket = socket_path("hub")?;
    let runtime_dir = hub_socket
        .parent()
        .context("a socket has a directory")?
        .to_owned();
    fits(&runtime_dir)?;
    std::fs::create_dir_all(&runtime_dir).context("the runtime directory")?;
    // Every socket in it takes calls as the user.
    std::fs::set_permissions(&runtime_dir, Permissions::from_mode(0o700))
        .context("the runtime directory")?;

    let store = Sqlite::default_file().map_err(|e| anyhow!("the hub's store: {e:?}"))?;
    if let Some(dir) = store.parent() {
        std::fs::create_dir_all(dir).context("the hub's directory")?;
        // A kept start holds its environment, so whatever secrets it was given.
        std::fs::set_permissions(dir, Permissions::from_mode(0o700))
            .context("the hub's directory")?;
    }
    let store = Sqlite::open(&store).map_err(|e| anyhow!("the hub's store: {e:?}"))?;
    let hub = Arc::new(Hub::new(store, Broadcast::new(), SystemClock));
    let hub = hub_rpc_socket::serve(listen(&hub_socket).await?, build.clone(), hub);
    let hub = tokio::spawn(hub);

    let root = directories::UserDirs::new()
        .context("no home directory")?
        .home_dir()
        .join("godel");
    std::fs::create_dir_all(&root).context("the root folder")?;
    let scope = scope(&runtime_dir)?;
    let holders = HolderSockets::new(runtime_dir.clone());
    let root = root.to_str().context("the root folder is not text")?;
    let root = Folder::parse(root).context("the root folder")?;
    let config = DaemonConfig { root, runtime_dir };
    let tree = HubTree::new(hub_socket.clone(), build.clone());
    let (daemon, background) = Daemon::open(config, scope, holders, tree, Urandom)
        .await
        .map_err(|e| anyhow!("workspaces: {e}"))?;
    let background = tokio::spawn(background);
    let workspaces = workspaces_rpc_socket::serve(
        listen(&socket_path("workspaces")?).await?,
        build.clone(),
        Arc::new(daemon),
    );
    let workspaces = tokio::spawn(workspaces);

    let views = HubViews::new(hub_socket, build.clone());
    let mux = wire_rpc_socket::serve(
        listen(&socket_path("mux")?).await?,
        build,
        Arc::new(mux_rpc_socket::Daemon::new(views)),
    );
    let mux = tokio::spawn(mux);

    tokio::select! {
        _ = hub => bail!("the hub stopped"),
        _ = background => bail!("workspaces stopped"),
        _ = workspaces => bail!("workspaces stopped"),
        _ = mux => bail!("the mux stopped"),
    }
}

/// Holders in systemd user scopes, in the slice `godel`.
#[cfg(target_os = "linux")]
fn scope(runtime_dir: &Path) -> anyhow::Result<SystemdScopes> {
    Ok(SystemdScopes::new(ScopeConfig {
        slice: SLICE.to_owned(),
        holder_program: std::env::current_exe().context("this binary's path")?,
        holder_args: Vec::new(),
        runtime_dir: runtime_dir.to_owned(),
        grace: GRACE,
    }))
}

/// Holders in process groups of their own.
#[cfg(target_os = "macos")]
fn scope(runtime_dir: &Path) -> anyhow::Result<MacScopes> {
    Ok(MacScopes::new(MacScopeConfig {
        holder_program: std::env::current_exe().context("this binary's path")?,
        holder_args: Vec::new(),
        runtime_dir: runtime_dir.to_owned(),
        grace: GRACE,
    }))
}

/// Refuses a runtime directory in which a holder's socket, its longest,
/// would be past what a socket's path takes.
fn fits(runtime_dir: &Path) -> anyhow::Result<()> {
    let slot = Slot::parse(&"0".repeat(32)).context("a slot is 32 hex digits")?;
    let socket = slot.files(runtime_dir).with_extension("sock");
    let n = socket.as_os_str().len();
    if n > SOCKET_MAX {
        bail!(
            "the runtime directory {} is too long: a holder's socket would be {n} bytes, over {SOCKET_MAX}",
            runtime_dir.display()
        );
    }
    Ok(())
}

/// Listens on `socket`, taking it over from a daemon that died, never from
/// one that answers.
async fn listen(socket: &Path) -> anyhow::Result<UnixListener> {
    match UnixStream::connect(socket).await {
        Ok(_) => bail!("a daemon already listens on {}", socket.display()),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) if e.kind() == ErrorKind::ConnectionRefused => {
            std::fs::remove_file(socket).context("the old socket")?;
        }
        Err(e) => return Err(e).context("the old socket"),
    }
    UnixListener::bind(socket).with_context(|| format!("listening on {}", socket.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_counts_the_holder_socket() {
        // A socket's path is at most 103 bytes on macOS, 107 on Linux, and a
        // holder's is `<dir>/holders/<32 hex>.sock`: 9 + 32 + 5 past the dir.
        let max = if cfg!(target_os = "macos") { 103 } else { 107 };
        let at = format!("/{}", "d".repeat(max - 46 - 1));
        assert!(fits(Path::new(&at)).is_ok());
        let over = format!("{at}d");
        let refused = fits(Path::new(&over)).unwrap_err().to_string();
        assert!(refused.contains("too long"), "{refused}");
    }
}
