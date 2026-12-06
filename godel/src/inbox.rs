//! `godel inbox`: add an item, list what waits, send it to a project, and
//! dismiss it or mark it done.

use std::io::Write as _;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use inbox::{Error, Intake, Item, ItemId, Source, Topics};
use inbox_topics_hub::HubTopics;
use serde_json::{Value, json};
use wire::{Build, Name, Path};
use wire_rpc_socket::{Client, socket_path};
use workspaces::Event;

use crate::command::{self, FAILED, REFUSED, USAGE};
use crate::random::random;

/// What `godel inbox` prints for a command line it cannot read.
const USAGE_TEXT: &str = "usage: godel inbox add <text> | godel inbox list [--json] | godel inbox send <item> <path> | godel inbox dismiss <item> | godel inbox done <item>";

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
            inbox::send_to(&mut topics, &id, &to, now()?)
                .await
                .map_err(wrong)?;
            Ok(String::new())
        }
        Verb::Dismiss(item) => {
            let id = item_id(&item)?;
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

/// Whether the tree holds a project at `path`, read as the caller from a
/// watch of `/` up to `Live`.
async fn is_project(path: &Path, caller: &Path, build: &Build) -> Result<bool, Unmade> {
    let socket = socket_path("workspaces").map_err(no_daemon)?;
    let client = Client::connect(&socket, build, caller.clone())
        .await
        .map_err(|e| (command::code(&e), command::said(&e)))?;
    let Value::Object(params) = json!({"path": Path::root()}) else {
        return Err(failed("a call's params are an object"));
    };
    let mut stream = client.stream("watch", params).await.map_err(failed)?;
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
    use super::*;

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
