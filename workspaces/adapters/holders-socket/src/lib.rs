//! The `holders` port of workspaces, both ends, on `wire-rpc-socket`: each
//! holder serves its calls at its slot's socket with the holder's version
//! in place of the build, and claims its slot with `flock` on its lock file.

use std::fs::File;
use std::future::Future;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::future::BoxFuture;
use futures::stream::BoxStream;
use futures::{FutureExt, StreamExt};
use serde_json::{Map, Value};
use tokio::net::UnixListener;
use tokio::sync::{mpsc, watch};
use wire::{Build, Describe, Fault, Path};
use wire_rpc_socket::{Client, Handler};
use workspaces::calls::{HOLDER_BUILD, holder_describe};
use workspaces::ports::{Answer, Found, HolderCalls, HolderConn, HolderSide, Holders};
use workspaces::{Failed, Slot};

/// How often a lock is tried, to learn its holder has gone.
const POLL: Duration = Duration::from_secs(1);

/// How long a holder tries to claim its lock: a daemon testing it holds it
/// for a moment.
const CLAIM: Duration = Duration::from_millis(200);

/// How long a claim, or a look for a new holder, waits between tries.
const TRY: Duration = Duration::from_millis(10);

/// How long a stream whose connection was lost waits for its holder's lock
/// to be released: a holder that dies closes its socket and drops its lock
/// as it exits, in either order.
const GONE: Duration = Duration::from_secs(1);

fn build() -> Build {
    Build(HOLDER_BUILD.to_owned())
}

/// The daemon's lock file, in the runtime directory. Part of the holder
/// version, as a holder's files are: `holder_files_match_their_version`.
pub const DAEMON_LOCK: &str = "server.lock";

/// A holder's lock file and socket. Part of the holder version:
/// `holder_files_match_their_version`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Files {
    /// Held by the holder for its life; records the path it holds, as
    /// text, once it has run a command.
    pub lock: PathBuf,
    /// Where it serves its calls.
    pub socket: PathBuf,
}

impl Files {
    /// The files of `slot`'s holder under `runtime_dir`.
    pub fn of(slot: &Slot, runtime_dir: &std::path::Path) -> Files {
        let files = slot.files(runtime_dir);
        Files {
            lock: files.with_extension("lock"),
            socket: files.with_extension("sock"),
        }
    }

    /// Whether no process holds the lock; a lock file that is not there is
    /// held by none.
    fn free(&self) -> io::Result<bool> {
        let lock = match File::open(&self.lock) {
            Ok(lock) => lock,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(true),
            Err(e) => return Err(e),
        };
        match lock.try_lock() {
            Ok(()) => Ok(true),
            Err(std::fs::TryLockError::WouldBlock) => Ok(false),
            Err(std::fs::TryLockError::Error(e)) => Err(e),
        }
    }

    /// Whether no process holds the lock, or none does by `within`.
    async fn released_within(&self, within: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + within;
        loop {
            if matches!(self.free(), Ok(true)) {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(TRY).await;
        }
    }

    /// Resolves once no process holds the lock.
    async fn released(self) {
        while !matches!(self.free(), Ok(true)) {
            tokio::time::sleep(POLL).await;
        }
    }

    /// The path the lock file records, if it records one.
    fn recorded(&self) -> Option<Path> {
        let record = std::fs::read_to_string(&self.lock).ok()?;
        Path::parse(&record).ok()
    }
}

/// A fault for whatever kept a call from its answer.
fn fault(error: wire_rpc_socket::Error) -> Fault {
    match error {
        wire_rpc_socket::Error::Fault(fault) => fault,
        other => Fault::Failed(format!("a holder did not answer: {other}")),
    }
}

fn late() -> Fault {
    Fault::Failed("a holder did not answer in time".to_owned())
}

/// A connection to the holder at `socket`, its version matched.
async fn connect(socket: &std::path::Path) -> Result<Client, wire_rpc_socket::Error> {
    Client::connect(socket, &build(), Path::root()).await
}

/// The daemon's end: its one-daemon lock, and the holders under one
/// runtime directory.
#[derive(Debug)]
pub struct HolderSockets {
    runtime_dir: PathBuf,
    daemon_lock: Mutex<Option<File>>,
}

impl HolderSockets {
    /// The holders whose files are under `runtime_dir`.
    pub fn new(runtime_dir: PathBuf) -> HolderSockets {
        HolderSockets {
            runtime_dir,
            daemon_lock: Mutex::new(None),
        }
    }
}

impl Holders for HolderSockets {
    async fn lock_daemon(&self) -> Result<(), Failed> {
        std::fs::create_dir_all(Slot::dir(&self.runtime_dir))
            .map_err(|e| Failed::because("could not make the runtime directory", e))?;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.runtime_dir.join(DAEMON_LOCK))
            .map_err(|e| Failed::because("could not open the daemon lock", e))?;
        let lock = tokio::task::spawn_blocking(move || lock.lock().map(|()| lock))
            .await
            .map_err(|e| Failed::because("could not wait for the daemon lock", e))?
            .map_err(|e| Failed::because("could not take the daemon lock", e))?;
        *self
            .daemon_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(lock);
        Ok(())
    }

    async fn slots(&self) -> Result<Vec<Slot>, Failed> {
        let dir = std::fs::read_dir(Slot::dir(&self.runtime_dir))
            .map_err(|e| Failed::because("could not read the holders", e))?;
        Ok(dir
            .flatten()
            .map(|file| file.path())
            .filter(|name| name.extension().is_some_and(|e| e == "lock"))
            .filter_map(|name| Slot::parse(name.file_stem()?.to_str()?))
            .collect())
    }

    async fn find(&self, slot: &Slot, within: Duration) -> Found {
        let files = Files::of(slot, &self.runtime_dir);
        if let Ok(Ok(_)) = tokio::time::timeout(within, connect(&files.socket)).await {
            return Found::Holding(Box::new(SocketConn { files }));
        }
        if let Ok(true) = files.free() {
            return Found::Dead;
        }
        match files.recorded() {
            Some(path) => Found::Other(path),
            None => Found::Unheld,
        }
    }

    async fn started(&self, slot: &Slot, within: Duration, each: Duration) -> Found {
        let deadline = tokio::time::Instant::now() + within;
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            let found = self.find(slot, left.min(each)).await;
            if matches!(found, Found::Holding(_)) || tokio::time::Instant::now() >= deadline {
                return found;
            }
            tokio::time::sleep(TRY).await;
        }
    }

    async fn forget(&self, slot: &Slot) -> Result<(), Failed> {
        let files = Files::of(slot, &self.runtime_dir);
        for file in [&files.socket, &files.lock] {
            match std::fs::remove_file(file) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(Failed::because("could not remove a holder's file", e)),
            }
        }
        Ok(())
    }

    fn follow_other(
        &self,
        slot: &Slot,
        after: Duration,
    ) -> impl Future<Output = ()> + Send + 'static {
        let released = Files::of(slot, &self.runtime_dir).released();
        async move {
            tokio::time::sleep(after).await;
            released.await;
        }
    }
}

/// A holder of this version, called with a connection per call.
struct SocketConn {
    files: Files,
}

impl HolderConn for SocketConn {
    fn call(
        &self,
        method: &str,
        params: Map<String, Value>,
        within: Duration,
    ) -> BoxFuture<'_, Result<Value, Fault>> {
        let method = method.to_owned();
        async move {
            let call = async {
                let mut client = connect(&self.files.socket).await.map_err(fault)?;
                client.call(&method, params).await.map_err(fault)
            };
            tokio::time::timeout(within, call)
                .await
                .unwrap_or_else(|_| Err(late()))
        }
        .boxed()
    }

    fn stream(
        &self,
        method: &str,
        params: Map<String, Value>,
        within: Duration,
    ) -> BoxFuture<'_, Result<BoxStream<'static, Result<Value, Failed>>, Fault>> {
        let method = method.to_owned();
        async move {
            let open = async {
                let client = connect(&self.files.socket).await.map_err(fault)?;
                client.stream(&method, params).await.map_err(fault)
            };
            let stream = tokio::time::timeout(within, open)
                .await
                .unwrap_or_else(|_| Err(late()))?;
            // A holder that goes, as when an end stops it, ends the stream
            // with no fault; a fault it sent, or a connection lost while it
            // still holds its lock, fails it.
            let files = self.files.clone();
            let items =
                futures::stream::unfold((stream, files), |(mut stream, files)| async move {
                    let lost = match stream.next().await? {
                        Ok(item) => return Some((Ok(item), (stream, files))),
                        Err(e @ wire_rpc_socket::Error::Lost(_)) => {
                            if files.released_within(GONE).await {
                                return None;
                            }
                            e
                        }
                        Err(e) => e,
                    };
                    Some((Err(Failed(lost.to_string())), (stream, files)))
                });
            Ok(items.boxed())
        }
        .boxed()
    }

    fn died(&self) -> BoxFuture<'static, ()> {
        self.files.clone().released().boxed()
    }

    fn recorded(&self) -> Option<Path> {
        self.files.recorded()
    }
}

/// A holder's end: it claims its slot, serves the daemon, and records the
/// path it holds.
#[derive(Debug)]
pub struct HolderSocket {
    runtime_dir: PathBuf,
    recorded: watch::Sender<bool>,
}

impl HolderSocket {
    /// The holder whose files are under `runtime_dir`.
    pub fn new(runtime_dir: PathBuf) -> HolderSocket {
        HolderSocket {
            runtime_dir,
            recorded: watch::Sender::new(false),
        }
    }
}

/// Takes `lock`, trying for [`CLAIM`] while another holds it.
async fn claim(lock: &File) -> Result<(), Failed> {
    let deadline = tokio::time::Instant::now() + CLAIM;
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(()),
            Err(std::fs::TryLockError::WouldBlock) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(TRY).await;
            }
            Err(e) => return Err(Failed::because("could not claim the path", e)),
        }
    }
}

impl HolderSide for HolderSocket {
    async fn serve<C: HolderCalls>(&self, slot: &Slot, calls: Arc<C>) -> Result<(), Failed> {
        let files = Files::of(slot, &self.runtime_dir);
        std::fs::create_dir_all(Slot::dir(&self.runtime_dir))
            .map_err(|e| Failed::because("could not make the holders' directory", e))?;
        // Held for the holder's life; the kernel drops it when it dies.
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&files.lock)
            .map_err(|e| Failed::because("could not open the lock file", e))?;
        claim(&lock).await?;
        let _ = std::fs::remove_file(&files.socket);
        let listener = UnixListener::bind(&files.socket)
            .map_err(|e| Failed::because("could not listen", e))?;
        let handler = Arc::new(Bridge {
            calls,
            describe: holder_describe(),
        });
        wire_rpc_socket::serve(listener, build(), handler).await;
        drop(lock);
        Ok(())
    }

    fn record(&self, slot: &Slot, path: &Path) -> Result<(), Failed> {
        let lock = Files::of(slot, &self.runtime_dir).lock;
        let record = path.to_string();
        std::fs::OpenOptions::new()
            .write(true)
            .open(lock)
            .and_then(|lock| {
                lock.set_len(0)?;
                lock.write_all_at(record.as_bytes(), 0)
            })
            .map_err(|e| Failed::because("could not record the path", e))?;
        self.recorded.send_replace(true);
        Ok(())
    }

    async fn first_command(&self, within: Duration) -> bool {
        let mut recorded = self.recorded.subscribe();
        matches!(
            tokio::time::timeout(within, recorded.wait_for(|r| *r)).await,
            Ok(Ok(_))
        )
    }
}

/// The holder core's calls as `wire-rpc-socket` serves them.
struct Bridge<C> {
    calls: Arc<C>,
    describe: Describe,
}

impl<C: HolderCalls> Handler for Bridge<C> {
    fn describe(&self) -> &Describe {
        &self.describe
    }

    async fn call(
        &self,
        method: &str,
        _caller: Path,
        params: Map<String, Value>,
    ) -> Result<wire_rpc_socket::Answer, Fault> {
        Ok(match self.calls.call(method, params).await? {
            Answer::Value(value) => wire_rpc_socket::Answer::Value(value),
            Answer::Stream(items) => wire_rpc_socket::Answer::Stream(forward(items)),
        })
    }
}

/// Passes a stream's items on as the server sends them; once the caller has
/// gone, the stream is dropped at once, even if it has nothing to give.
fn forward(
    mut items: BoxStream<'static, Result<Value, Fault>>,
) -> mpsc::Receiver<Result<Value, Fault>> {
    let (sender, receiver) = mpsc::channel(1);
    tokio::spawn(async move {
        loop {
            let item = tokio::select! {
                item = items.next() => item,
                () = sender.closed() => return,
            };
            let Some(item) = item else {
                return;
            };
            if sender.send(item).await.is_err() {
                return;
            }
        }
    });
    receiver
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot() -> Slot {
        Slot::of(std::path::Path::new("/t"), &Path::parse("/a").unwrap())
    }

    #[tokio::test]
    async fn find_tells_holders_apart() {
        let dir = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let holders = HolderSockets::new(dir.path().to_owned());
        holders.lock_daemon().await.unwrap();
        let files = Files::of(&slot(), dir.path());
        let within = Duration::from_millis(200);
        assert!(matches!(holders.find(&slot(), within).await, Found::Dead));

        // Held and listening, but never answering: of no version it knows.
        let lock = File::create(&files.lock).unwrap();
        lock.lock().unwrap();
        let _listener = std::os::unix::net::UnixListener::bind(&files.socket).unwrap();
        assert!(matches!(holders.find(&slot(), within).await, Found::Unheld));
        std::fs::write(&files.lock, "/a").unwrap();
        let found = holders.find(&slot(), within).await;
        assert!(matches!(&found, Found::Other(p) if *p == Path::parse("/a").unwrap()));
        assert_eq!(holders.slots().await.unwrap(), [slot()]);

        drop(lock);
        let follow = holders.follow_other(&slot(), Duration::ZERO);
        tokio::time::timeout(Duration::from_secs(5), follow)
            .await
            .unwrap();
        assert!(matches!(holders.find(&slot(), within).await, Found::Dead));
    }

    #[tokio::test]
    async fn forget_removes_the_lock_and_socket() {
        let dir = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let holders = HolderSockets::new(dir.path().to_owned());
        holders.lock_daemon().await.unwrap();
        let files = Files::of(&slot(), dir.path());
        std::fs::write(&files.lock, "/a").unwrap();
        let _listener = std::os::unix::net::UnixListener::bind(&files.socket).unwrap();
        holders.forget(&slot()).await.unwrap();
        assert!(!files.lock.exists() && !files.socket.exists());
        assert!(holders.slots().await.unwrap().is_empty());
        // Files already gone are forgotten all the same.
        holders.forget(&slot()).await.unwrap();
    }

    /// A dead holder is followed no sooner than asked, so a daemon that
    /// cannot stop its scope tries again at that pace, not at once.
    #[tokio::test]
    async fn follow_other_waits_its_after() {
        let dir = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let holders = HolderSockets::new(dir.path().to_owned());
        let after = Duration::from_millis(300);
        let begun = tokio::time::Instant::now();
        holders.follow_other(&slot(), after).await;
        assert!(begun.elapsed() >= after, "{:?}", begun.elapsed());
    }

    /// A fake holder at `files`' socket: answers `build` as this version,
    /// then answers one stream call and sends `after`, or closes the
    /// connection if it is none.
    fn fake_holder(files: &Files, after: Option<&'static str>) -> std::thread::JoinHandle<()> {
        use std::io::{BufRead, BufReader, Write};
        use wire::{BuildAnswer, Message, Reply, Request};
        let listener = std::os::unix::net::UnixListener::bind(&files.socket).unwrap();
        std::thread::spawn(move || {
            let (conn, _) = listener.accept().unwrap();
            let mut writer = &conn;
            for line in BufReader::new(&conn).lines() {
                let request = Request::read(&line.unwrap()).unwrap().unwrap();
                let value = if request.method == wire::BUILD {
                    serde_json::to_value(BuildAnswer::Matched(build())).unwrap()
                } else {
                    Value::Null
                };
                let reply = Message::Reply(Reply::Result(request.id, value));
                writer
                    .write_all((reply.to_line() + "\n").as_bytes())
                    .unwrap();
                if request.method != wire::BUILD {
                    break;
                }
            }
            if let Some(after) = after {
                writer.write_all(after.as_bytes()).unwrap();
                // Holds the connection, as a live holder would.
                std::thread::sleep(Duration::from_secs(5));
            }
        })
    }

    /// A lost stream ends with no fault only once its holder is gone: one
    /// that sends what is not the call format, and still holds its lock,
    /// fails it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_lost_stream_fails_unless_its_holder_is_gone() {
        let dir = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let files = Files::of(&slot(), dir.path());
        std::fs::create_dir_all(files.lock.parent().unwrap()).unwrap();
        let conn = SocketConn {
            files: files.clone(),
        };
        let within = Duration::from_secs(5);

        let lock = File::create(&files.lock).unwrap();
        lock.lock().unwrap();
        let _garbage = fake_holder(&files, Some("not the call format\n"));
        let mut items = conn.stream("attach", Map::new(), within).await.unwrap();
        let item = tokio::time::timeout(within, items.next()).await.unwrap();
        assert!(matches!(item, Some(Err(_))), "{item:?}");

        std::fs::remove_file(&files.socket).unwrap();
        let closed = fake_holder(&files, None);
        let mut items = conn.stream("attach", Map::new(), within).await.unwrap();
        drop(lock);
        closed.join().unwrap();
        let item = tokio::time::timeout(within, items.next()).await.unwrap();
        assert!(item.is_none(), "{item:?}");
    }

    /// A quiet stream is dropped once its caller goes, not at its next
    /// item: it holds the holder's viewer.
    #[tokio::test]
    async fn forward_lets_a_quiet_stream_go_with_its_caller() {
        let alive = Arc::new(());
        let held = alive.clone();
        let quiet = futures::stream::pending::<Result<Value, Fault>>()
            .inspect(move |_| {
                let _ = &held;
            })
            .boxed();
        let receiver = forward(quiet);
        tokio::task::yield_now().await;
        assert_eq!(Arc::strong_count(&alive), 2, "the stream is forwarded");
        drop(receiver);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while Arc::strong_count(&alive) > 1 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the stream outlived its caller"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}
