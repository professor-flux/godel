//! `godel inbox`: add an item, list what waits, send it to a project, and
//! dismiss it or mark it done; set up and run the Telegram intake.

use std::future::Future;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use inbox::{Error, Failed, Held, INTAKE_LABEL, Intake, Item, ItemId, Source, Topics};
use inbox_intake_telegram::{Bot, BotError, HttpBot, Token, read_update};
use inbox_topics_hub::HubTopics;
use serde_json::{Value, json};
use wire::{Build, Name, Path, Topic};
use wire_rpc_socket::{Client, socket_path};
use workspaces::{Event, Kind, Process};

use crate::command::{self, FAILED, REFUSED, USAGE};
use crate::random::random;

/// What `godel inbox` prints for a command line it cannot read.
const USAGE_TEXT: &str = "usage: godel inbox add <text> | godel inbox list [--json] | godel inbox send <item> <path> | godel inbox dismiss <item> | godel inbox done <item> | godel inbox setup telegram | godel inbox intake telegram --config <file>";

/// Where `setup telegram` writes the bot's config, below the home folder.
const CONFIG: &str = ".config/godel/telegram.json";

/// How many characters of an item's text a listed row shows.
const SHOWN: usize = 80;

/// Runs the verb `args` names.
pub async fn run(args: &[String], build: Build) -> ExitCode {
    let parsed = match args {
        [verb, text] if verb == "add" => Verb::Add(text.clone()),
        [verb] if verb == "list" => Verb::List { json: false },
        [verb, flag] if verb == "list" && flag == "--json" => Verb::List { json: true },
        [verb, item, path] if verb == "send" => Verb::Send(item.clone(), path.clone()),
        [verb, item] if verb == "dismiss" => Verb::Dismiss(item.clone()),
        [verb, item] if verb == "done" => Verb::Done(item.clone()),
        [verb, source] if verb == "setup" && source == "telegram" => {
            return setup(build).await;
        }
        [verb, source, flag, file]
            if verb == "intake" && source == "telegram" && flag == "--config" =>
        {
            return intake(PathBuf::from(file), build).await;
        }
        _ => {
            eprintln!("{USAGE_TEXT}");
            return ExitCode::from(USAGE);
        }
    };
    let caller = match command::caller(&build).await {
        Ok(caller) => caller,
        Err(unmade) => {
            eprintln!("{}", unmade.why());
            return ExitCode::from(unmade.code());
        }
    };
    match made(parsed, &caller, &build).await {
        Ok(out) => {
            // A reader that left has what it wanted.
            let _ = std::io::stdout().write_all(out.as_bytes());
            ExitCode::SUCCESS
        }
        Err((code, why)) => {
            eprintln!("inbox: {why}");
            ExitCode::from(code)
        }
    }
}

enum Verb {
    Add(String),
    List { json: bool },
    Send(String, String),
    Dismiss(String),
    Done(String),
}

/// Why a verb did not complete: its exit code, and what it says.
type Unmade = (u8, String);

fn refused(why: impl Into<String>) -> Unmade {
    (REFUSED, why.into())
}

fn failed(why: impl std::fmt::Display) -> Unmade {
    (FAILED, why.to_string())
}

fn no_daemon(why: std::io::Error) -> Unmade {
    let error = wire_rpc_socket::Error::NoDaemon(why);
    (command::code(&error), command::said(&error))
}

fn wrong(error: Error) -> Unmade {
    match error {
        Error::Refused(why) => refused(why.to_string()),
        Error::Failed(why) => failed(why),
    }
}

fn item_id(text: &str) -> Result<ItemId, Unmade> {
    ItemId::parse(text).ok_or((USAGE, format!("{text:?} is not an item id")))
}

/// Milliseconds since the epoch.
fn now() -> Result<u64, Unmade> {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(failed)?;
    u64::try_from(since.as_millis()).map_err(failed)
}

/// What the verb prints.
async fn made(verb: Verb, caller: &Path, build: &Build) -> Result<String, Unmade> {
    let socket = socket_path("hub").map_err(no_daemon)?;
    // One value for the whole run: its deadline covers all its hub calls.
    let mut topics = HubTopics::new(socket, build.clone(), caller.clone());
    match verb {
        Verb::Add(text) => {
            let bytes = random::<8>().map_err(failed)?;
            let id = ItemId::drawn(bytes);
            let source = if caller.is_root() {
                Source::Terminal
            } else {
                Source::Agent
            };
            let item = Item {
                source,
                links: links(&text),
                text,
                received: now()?,
            };
            inbox::add(&mut topics, caller, id.clone(), item)
                .await
                .map_err(wrong)?;
            Ok(format!("{}\n", id.as_str()))
        }
        Verb::List { json } => list(&mut topics, caller, json).await,
        Verb::Send(item, path) => {
            let id = item_id(&item)?;
            let to = Path::parse(&path).map_err(|_| (USAGE, format!("{path:?} is not a path")))?;
            if !is_project(&to, caller, build).await? {
                return Err(refused(format!("no project at {to}")));
            }
            release_if_stuck(&mut topics, &id, caller, build).await?;
            inbox::send_to(&mut topics, &id, &to, now()?)
                .await
                .map_err(wrong)?;
            Ok(String::new())
        }
        Verb::Dismiss(item) => {
            let id = item_id(&item)?;
            release_if_stuck(&mut topics, &id, caller, build).await?;
            inbox::dismiss_item(&mut topics, &id).await.map_err(wrong)?;
            Ok(String::new())
        }
        Verb::Done(item) => {
            let id = item_id(&item)?;
            let project = project_of(caller)?;
            inbox::mark_done(&mut topics, &project, &id)
                .await
                .map_err(wrong)?;
            Ok(String::new())
        }
    }
}

/// Runs the Telegram intake with the config at `file`, as the godel process
/// it is; it ends only where it cannot go on.
async fn intake(file: PathBuf, build: Build) -> ExitCode {
    let caller = match command::caller(&build).await {
        Ok(caller) => caller,
        Err(unmade) => {
            eprintln!("{}", unmade.why());
            return ExitCode::from(unmade.code());
        }
    };
    match intake_as(&caller, &file, &build).await {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(ended)) => {
            eprintln!("inbox: {ended}");
            ExitCode::from(REFUSED)
        }
        Err((code, why)) => {
            eprintln!("inbox: {why}");
            ExitCode::from(code)
        }
    }
}

async fn intake_as(
    caller: &Path,
    file: &std::path::Path,
    build: &Build,
) -> Result<Result<(), inbox_intake_telegram::RunError>, Unmade> {
    if caller.is_root() {
        return Err(refused(
            "run me as a godel process: godel inbox setup telegram",
        ));
    }
    let (config, token) = inbox_intake_telegram::load(file)
        .map_err(|why| refused(format!("{}: {why}", file.display())))?;
    let mut bot = HttpBot::new(token).map_err(failed)?;
    let mut topics = EachCall {
        socket: socket_path("hub").map_err(no_daemon)?,
        build: build.clone(),
        caller: caller.clone(),
    };
    eprintln!(
        "inbox: taking in messages from {} chat(s)",
        config.chats().len()
    );
    Ok(inbox_intake_telegram::run(
        &mut bot,
        &mut topics,
        caller,
        &config,
        &mut std::io::stderr(),
    )
    .await)
}

/// The hub, reached by a fresh `HubTopics` for each call, so a run that
/// lasts days gives each call its own deadline.
struct EachCall {
    socket: PathBuf,
    build: Build,
    caller: Path,
}

impl EachCall {
    fn fresh(&self) -> HubTopics {
        HubTopics::new(self.socket.clone(), self.build.clone(), self.caller.clone())
    }
}

impl Topics for EachCall {
    fn declare(
        &mut self,
        topic: &Topic,
        schema: Value,
    ) -> impl Future<Output = Result<(), Failed>> + Send {
        let (mut hub, topic) = (self.fresh(), topic.clone());
        async move { hub.declare(&topic, schema).await }
    }

    fn publish(
        &mut self,
        topic: &Topic,
        value: Value,
    ) -> impl Future<Output = Result<(), Failed>> + Send {
        let (mut hub, topic) = (self.fresh(), topic.clone());
        async move { hub.publish(&topic, value).await }
    }

    fn held(
        &mut self,
        under: &Path,
        prefix: &Name,
    ) -> impl Future<Output = Result<Held, Failed>> + Send {
        let (mut hub, under, prefix) = (self.fresh(), under.clone(), prefix.clone());
        async move { hub.held(&under, &prefix).await }
    }
}

/// Asks for the bot's token, writes the config, records the chat that sends
/// `/start <code>` with a one-time code, and starts the intake as a plain process directly under `/`.
async fn setup(build: Build) -> ExitCode {
    let made = async {
        let caller = command::caller(&build)
            .await
            .map_err(|unmade| (unmade.code(), unmade.why().to_owned()))?;
        if !caller.is_root() {
            return Err(refused("run setup as yourself, outside godel's processes"));
        }
        let home = directories::BaseDirs::new()
            .ok_or_else(|| failed("no home folder"))?
            .home_dir()
            .to_owned();
        let file = home.join(CONFIG);
        if let Some(path) = existing_intake(&build).await? {
            return Err(refused(format!(
                "an intake is already set up as {path}, labelled {INTAKE_LABEL}: \
                 end it first: godel workspaces end {path}"
            )));
        }
        let mut out = std::io::stdout();
        let code: String = random::<8>()
            .map_err(failed)?
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        set_up(
            &file,
            &mut std::io::stdin().lock(),
            &mut out,
            &code,
            HttpBot::new,
        )
        .await?;
        let path = start_intake(&file, &build).await?;
        Ok::<_, Unmade>(format!(
            "The intake runs as {path}, labelled {INTAKE_LABEL}.\n\
             Telegram keeps a message at most 24 h while the intake is stopped; \
             if it stops, run it again: godel workspaces run {path}\n"
        ))
    };
    match made.await {
        Ok(said) => {
            print!("{said}");
            ExitCode::SUCCESS
        }
        Err((code, why)) => {
            eprintln!("inbox: {why}");
            ExitCode::from(code)
        }
    }
}

/// The steps of setup before the intake starts: the token from `input`, then
/// the chat of the first message whose text is exactly `/start <code>`, and
/// only then the config at `file` (private before anything is written) and
/// the update confirmed. A setup cut short leaves `file` as it was. Every update before it is confirmed and ignored, so an
/// old message, a stranger, a channel post or a wrong code is never allowed.
async fn set_up<B: Bot>(
    file: &std::path::Path,
    input: &mut impl BufRead,
    out: &mut impl Write,
    code: &str,
    bot: impl FnOnce(Token) -> Result<B, BotError>,
) -> Result<(), Unmade> {
    write!(out, "Your bot's token, from @BotFather: ").map_err(failed)?;
    out.flush().map_err(failed)?;
    let mut line = String::new();
    input.read_line(&mut line).map_err(failed)?;
    if line.trim().is_empty() {
        return Err((USAGE, "no token given".to_owned()));
    }
    let token = Token::new(line.trim().to_owned());
    writeln!(out, "Now send /start {code} to your bot from Telegram.").map_err(failed)?;
    let mut bot = bot(token.clone()).map_err(failed)?;
    let again = |why: BotError| {
        failed(format!(
            "{why}; nothing was written: run godel inbox setup telegram again"
        ))
    };
    let start = format!("/start {code}");
    let update = loop {
        let raws = bot
            .updates(inbox_intake_telegram::POLL_S)
            .await
            .map_err(again)?;
        let sent = raws
            .iter()
            .filter(|raw| raw.get("message").is_some())
            .filter_map(read_update)
            .find(|update| update.text.as_deref() == Some(start.as_str()));
        if let Some(update) = sent {
            break update;
        }
        let last = raws
            .iter()
            .filter_map(|raw| raw.get("update_id").and_then(Value::as_i64))
            .max();
        if let Some(last) = last {
            bot.confirm(last.saturating_add(1)).await.map_err(again)?;
        }
    };
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(failed)?;
    }
    inbox_intake_telegram::save(file, &token, &[update.chat]).map_err(failed)?;
    bot.confirm(update.update_id.saturating_add(1))
        .await
        .map_err(again)?;
    writeln!(
        out,
        "Wrote {}.\nMessages from chat {} will be taken in.",
        file.display(),
        update.chat
    )
    .map_err(failed)?;
    Ok(())
}

/// Starts `godel inbox intake telegram --config <file>` as a plain process
/// directly under `/`, and gives its path.
async fn start_intake(file: &std::path::Path, build: &Build) -> Result<String, Unmade> {
    let command = intake_command(file)?;
    let Value::Object(params) = json!({
        "parent": Path::root(),
        "label": INTAKE_LABEL,
        "command": command,
        "kind": workspaces::Kind::Plain,
    }) else {
        return Err(failed("a call's params are an object"));
    };
    let socket = socket_path("workspaces").map_err(no_daemon)?;
    let said = |e: wire_rpc_socket::Error| (command::code(&e), command::said(&e));
    let mut client = Client::connect(&socket, build, Path::root())
        .await
        .map_err(said)?;
    let process = client.call("start", params).await.map_err(said)?;
    process
        .get("path")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| failed(format!("start gave {process}")))
}

/// The intake's command: `godel inbox intake telegram --config <file>`. It
/// names the config's path only, never the token, since the tree, and so the
/// hub, keeps every process's command.
fn intake_command(file: &std::path::Path) -> Result<workspaces::Command, Unmade> {
    let file = file
        .to_str()
        .ok_or_else(|| failed(format!("{} is not UTF-8", file.display())))?;
    Ok(workspaces::Command::new("godel")
        .arg("inbox")
        .arg("intake")
        .arg("telegram")
        .arg("--config")
        .arg(file))
}

/// The intake among `processes`: the plain process directly under `/`
/// labelled `INTAKE_LABEL`.
fn intake_in<'a>(processes: impl IntoIterator<Item = &'a Process>) -> Option<Path> {
    processes
        .into_iter()
        .find(|p| {
            p.path.parent().is_root() && p.kind == Kind::Plain && p.label.as_str() == INTAKE_LABEL
        })
        .map(|p| p.path.clone())
}

/// The intake the tree holds now, read as the user from a watch of `/` up
/// to `Live`, running or not.
async fn existing_intake(build: &Build) -> Result<Option<Path>, Unmade> {
    let mut processes = std::collections::BTreeMap::new();
    let mut stream = watch_root(&Path::root(), build).await?;
    while let Some(item) = stream.next().await {
        let item = item.map_err(failed)?;
        match serde_json::from_value(item).map_err(failed)? {
            Event::Changed(process) => {
                processes.insert(process.path.clone(), process);
            }
            Event::Ended(ended) => {
                processes.remove(&ended);
            }
            Event::Live => return Ok(intake_in(processes.values())),
            Event::Project(_) => {}
        }
    }
    Err(failed("the watch ended before Live"))
}

/// A watch of the whole tree, as `caller`.
async fn watch_root(caller: &Path, build: &Build) -> Result<wire_rpc_socket::Stream, Unmade> {
    let socket = socket_path("workspaces").map_err(no_daemon)?;
    let client = Client::connect(&socket, build, caller.clone())
        .await
        .map_err(|e| (command::code(&e), command::said(&e)))?;
    let Value::Object(params) = json!({"path": Path::root()}) else {
        return Err(failed("a call's params are an object"));
    };
    client.stream("watch", params).await.map_err(failed)
}

/// The project the caller's session is in.
fn project_of(caller: &Path) -> Result<Path, Unmade> {
    bridge::Session::new(caller.clone())
        .and_then(|session| session.project())
        .ok_or_else(|| refused("this is not run from a session in a project"))
}

/// The words of `text` that start `http://` or `https://`.
fn links(text: &str) -> Vec<String> {
    text.split_whitespace()
        .filter(|word| word.starts_with("http://") || word.starts_with("https://"))
        .map(str::to_owned)
        .collect()
}

/// What the user sees of the inbox, or what the session's project holds.
async fn list(topics: &mut HubTopics, caller: &Path, json: bool) -> Result<String, Unmade> {
    let now = now()?;
    if caller.is_root() {
        let held = topics
            .held(&Path::root(), &name("intake"))
            .await
            .map_err(failed)?;
        let rows = inbox::unsorted(&held);
        if json {
            let rows: Vec<Value> = rows
                .iter()
                .map(|(owner, id, intake)| {
                    let to = match intake {
                        Intake::Sending { to, .. } => Some(to.to_string()),
                        _ => None,
                    };
                    json!({"id": id.as_str(), "owner": owner, "item": intake.item(), "sending": to})
                })
                .collect();
            return Ok(format!("{}\n", Value::Array(rows)));
        }
        let mut out = String::new();
        for (_, id, intake) in &rows {
            let Some(item) = intake.item() else { continue };
            out.push_str(&row(id, item, now));
            if let Intake::Sending { to, .. } = intake {
                out.push_str(&format!(" (sending to {to})"));
            }
            out.push('\n');
        }
        return Ok(out);
    }
    let project = project_of(caller)?;
    let held = topics
        .held(&project, &name("inbox"))
        .await
        .map_err(failed)?;
    let items = inbox::new_items(&held, &project);
    if json {
        let rows: Vec<Value> = items
            .iter()
            .map(|(id, item)| json!({"id": id.as_str(), "item": item}))
            .collect();
        return Ok(format!("{}\n", Value::Array(rows)));
    }
    Ok(items
        .iter()
        .map(|(id, item)| format!("{}\n", row(id, item, now)))
        .collect())
}

fn name(text: &str) -> Name {
    match Name::parse(text) {
        Ok(name) => name,
        Err(_) => unreachable!("a family is a name"),
    }
}

/// `<id>  <source>  <age>  <text cut to 80>`.
fn row(id: &ItemId, item: &Item, now: u64) -> String {
    let source = match item.source {
        Source::Telegram => "telegram",
        Source::Terminal => "terminal",
        Source::Agent => "agent",
    };
    let text: String = item
        .text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(SHOWN)
        .collect();
    format!(
        "{}  {source}  {}  {text}",
        id.as_str(),
        age(now.saturating_sub(item.received))
    )
}

/// `ms` as its largest whole unit: `5s`, `3m`, `2h` or `4d`.
fn age(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m", seconds / 60),
        3600..=86399 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86400),
    }
}

/// Returns `id` to `Unsorted` where it is a send cut short to a path that is
/// no project in the tree now, so it can be sent elsewhere or dismissed.
async fn release_if_stuck(
    topics: &mut HubTopics,
    id: &ItemId,
    caller: &Path,
    build: &Build,
) -> Result<(), Unmade> {
    let held = topics
        .held(&Path::root(), &name("intake"))
        .await
        .map_err(failed)?;
    let Some(to) = sending_to(&held, id) else {
        return Ok(());
    };
    if is_project(&to, caller, build).await? {
        return Ok(());
    }
    inbox::release_item(topics, id).await.map_err(wrong)
}

/// The project `id` is being sent to, where it is `Sending`.
fn sending_to(held: &Held, id: &ItemId) -> Option<Path> {
    inbox::unsorted(held)
        .into_iter()
        .find_map(|(_, found, intake)| match intake {
            Intake::Sending { to, .. } if &found == id => Some(to),
            _ => None,
        })
}

/// Whether the tree holds a project at `path`, read as the caller from a
/// watch of `/` up to `Live`.
async fn is_project(path: &Path, caller: &Path, build: &Build) -> Result<bool, Unmade> {
    let mut stream = watch_root(caller, build).await?;
    let mut found = false;
    while let Some(item) = stream.next().await {
        let item = item.map_err(failed)?;
        match serde_json::from_value(item.clone()).map_err(failed)? {
            Event::Project(project) if &project.path == path => found = true,
            Event::Ended(ended) if &ended == path => found = false,
            Event::Live => return Ok(found),
            _ => {}
        }
    }
    Err(failed("the watch ended before Live"))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    /// A bot that answers each poll from a script, then as unreachable.
    struct Script {
        answers: Vec<Vec<Value>>,
        confirmed: std::sync::Arc<std::sync::Mutex<Vec<i64>>>,
    }

    impl Bot for Script {
        async fn updates(&mut self, _: u32) -> Result<Vec<Value>, BotError> {
            if self.answers.is_empty() {
                return Err(BotError::Other("cannot connect to telegram".into()));
            }
            Ok(self.answers.remove(0))
        }

        async fn confirm(&mut self, offset: i64) -> Result<(), BotError> {
            self.confirmed.lock().unwrap().push(offset);
            Ok(())
        }

        async fn webhook_set(&mut self) -> Result<bool, BotError> {
            Ok(false)
        }
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        loop {
            if let std::task::Poll::Ready(output) = future.as_mut().poll(&mut context) {
                return output;
            }
        }
    }

    #[test]
    fn setup_leaves_the_config_alone_until_a_chat_is_recorded() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(CONFIG);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        inbox_intake_telegram::save(&file, &Token::new("1:old".into()), &[77]).unwrap();
        let before = std::fs::read(&file).unwrap();
        let mut out = Vec::new();
        let unreachable = |_: Token| {
            Ok(Script {
                answers: Vec::new(),
                confirmed: Default::default(),
            })
        };
        let (code, why) = block_on(set_up(
            &file,
            &mut "123:SECRET\n".as_bytes(),
            &mut out,
            "c0de",
            unreachable,
        ))
        .unwrap_err();
        assert_eq!(code, FAILED);
        assert!(why.contains("cannot connect to telegram"), "{why}");
        assert!(why.contains("setup telegram again"), "{why}");
        assert!(!why.contains("SECRET"), "{why}");
        let said = String::from_utf8(out).unwrap();
        assert!(said.contains("send /start c0de to your bot"), "{said}");
        assert!(!said.contains("SECRET"), "{said}");
        assert!(!said.contains("Wrote"), "{said}");
        assert_eq!(std::fs::read(&file).unwrap(), before);
    }

    #[test]
    fn the_token_is_not_in_the_intake_command() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(CONFIG);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        inbox_intake_telegram::save(&file, &Token::new("123:SECRET".into()), &[77]).unwrap();
        let command = intake_command(&file).unwrap();
        let words: Vec<&str> = std::iter::once(command.program())
            .chain(command.args().iter().map(String::as_str))
            .collect();
        let file = file.to_str().unwrap();
        assert_eq!(
            words,
            ["godel", "inbox", "intake", "telegram", "--config", file]
        );
        assert!(command.vars().is_empty());
        let published = serde_json::to_string(&command).unwrap();
        assert!(!published.contains("SECRET"), "{published}");
    }

    #[test]
    fn the_intake_is_the_plain_process_under_the_root_labelled_inbox() {
        let process = |path: &str, label: &str, kind| workspaces::Process {
            path: Path::parse(path).unwrap(),
            label: workspaces::Label::parse(label).unwrap(),
            command: workspaces::Command::new("sleep"),
            status: workspaces::Status::Running,
            kind,
            folder: workspaces::Folder::parse("/").unwrap(),
        };
        let plain = workspaces::Kind::Plain;
        let tree = [
            process("/a1", "notes", plain),
            process("/p1/b2", "inbox", plain),
            process("/c3", "inbox", workspaces::Kind::Session),
        ];
        assert_eq!(intake_in(&tree), None);
        let tree = [tree[0].clone(), process("/d4", "inbox", plain)];
        assert_eq!(intake_in(&tree), Some(Path::parse("/d4").unwrap()));
    }

    /// A message update from `chat` saying `text`.
    fn said_in(update_id: i64, chat: i64, text: &str) -> Value {
        json!({
            "update_id": update_id,
            "message": {"message_id": 1, "date": 1, "chat": {"id": chat}, "text": text}
        })
    }

    /// Runs setup with the code `c0de` against `answers`; gives the chats
    /// recorded and the offsets confirmed.
    fn set_up_with(answers: Vec<Vec<Value>>) -> (Vec<i64>, Vec<i64>) {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(CONFIG);
        let confirmed = std::sync::Arc::default();
        let bot = Script {
            answers,
            confirmed: std::sync::Arc::clone(&confirmed),
        };
        let mut out = Vec::new();
        block_on(set_up(
            &file,
            &mut "1:a\n".as_bytes(),
            &mut out,
            "c0de",
            |_| Ok(bot),
        ))
        .unwrap();
        let said = String::from_utf8(out).unwrap();
        assert!(said.contains("/start c0de"), "{said}");
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let (config, _) = inbox_intake_telegram::load(&file).unwrap();
        let confirmed = confirmed.lock().unwrap().clone();
        (config.chats().to_vec(), confirmed)
    }

    #[test]
    fn setup_records_the_chat_that_sent_start() {
        let (chats, confirmed) =
            set_up_with(vec![Vec::new(), vec![said_in(40, 77, "/start c0de")]]);
        assert_eq!(chats, [77]);
        assert_eq!(confirmed, [41]);
    }

    #[test]
    fn setup_ignores_messages_before_the_code() {
        let channel = json!({
            "update_id": 31,
            "channel_post": {"message_id": 1, "date": 1, "chat": {"id": -5}, "text": "/start c0de"}
        });
        let (chats, confirmed) = set_up_with(vec![
            vec![said_in(30, 66, "hi"), channel],
            vec![said_in(40, 66, "/start"), said_in(41, 77, "/start c0de")],
        ]);
        assert_eq!(chats, [77]);
        assert_eq!(confirmed, [32, 42]);
    }

    #[test]
    fn setup_ignores_a_wrong_code() {
        let (chats, confirmed) = set_up_with(vec![
            vec![said_in(40, 66, "/start beef")],
            vec![said_in(41, 66, "/start c0de now")],
            vec![said_in(42, 77, "/start c0de")],
        ]);
        assert_eq!(chats, [77]);
        assert_eq!(confirmed, [41, 42, 43]);
    }

    #[test]
    fn setup_with_no_token_is_a_usage_error() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(CONFIG);
        let refused = block_on(set_up(
            &file,
            &mut "\n".as_bytes(),
            &mut Vec::new(),
            "c0de",
            |_| -> Result<Script, BotError> { unreachable!("no bot without a token") },
        ))
        .unwrap_err();
        assert_eq!(refused.0, USAGE);
        assert!(!file.exists());
    }

    #[test]
    fn links_are_the_words_that_start_a_url() {
        assert_eq!(
            links("see https://a.example/x and http://b.example, not ftp://c or xhttps://d"),
            ["https://a.example/x", "http://b.example,"]
        );
        assert!(links("nothing here").is_empty());
    }

    #[test]
    fn an_age_is_its_largest_unit() {
        assert_eq!(age(5_000), "5s");
        assert_eq!(age(180_000), "3m");
        assert_eq!(age(7_200_000), "2h");
        assert_eq!(age(4 * 86_400_000), "4d");
    }

    #[test]
    fn a_row_cuts_the_text_to_eighty() {
        let id = ItemId::drawn([1; 8]);
        let item = Item {
            source: Source::Terminal,
            text: format!("a\nb {}", "x".repeat(200)),
            links: Vec::new(),
            received: 0,
        };
        let shown = row(&id, &item, 5_000);
        assert!(shown.starts_with("t-0101010101010101  terminal  5s  a b xxx"));
        let text = shown.split("  ").nth(3).unwrap();
        assert_eq!(text.chars().count(), 80, "{shown}");
    }
}
