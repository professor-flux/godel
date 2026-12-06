//! What the agent is told when a session starts: who it is, its rules, and
//! where to learn the rest. Every hub call is in the guide, so the start stays
//! short. At a prompt it is told only its project's inbox items new since.

use wire::{Name, Path};

use crate::{Held, InboxItem, Memory, Named, Session};

/// The most a hook's text holds before the harness moves it to a file.
pub const LIMIT: usize = 10_000;

/// The inbox's header at a start.
const INBOX: &str = "Your inbox (godel inbox done ITEM when used):";

/// The inbox's header at a prompt.
const NEW: &str = "New in your inbox:";

/// The most characters of an item's text told.
const ITEM_TEXT: usize = 200;

/// Who the session is: `<project>/<label> (<path>)`, or the path alone where
/// workspaces gave no name.
fn who(session: &Session, named: Option<&Named>) -> String {
    match named {
        Some(named) => format!("{} ({session})", named.title()),
        None => session.to_string(),
    }
}

/// The agent's rules: who it is, its two habits, a secret's rule, and the guide.
pub fn rules(session: &Session, named: Option<&Named>) -> String {
    format!(
        "You run in godel as {}.
After a turn of real work, before you end it, publish a report.
Keep your task list current, and publish it whole each time.
Never publish a secret.
Run `godel guide` before you use the hub: it shows who is nearby, what you may touch, and how to publish.",
        who(session, named)
    )
}

/// `text` joined to `told` if the two fit `limit`.
fn add(told: &mut String, text: &str, limit: usize) -> bool {
    let fits = told.chars().count() + text.chars().count() + 2 <= limit;
    if fits {
        told.push_str("\n\n");
        told.push_str(text);
    }
    fits
}

/// Each kept memory of `owner` in `held`: its name, title and text.
fn kept<'a>(held: &'a Held, owner: &Path) -> Vec<(&'a Name, String, String)> {
    held.memories
        .iter()
        .filter(|(topic, _)| &topic.owner == owner)
        .filter_map(|(topic, value)| match Memory::read(value)? {
            Memory::Kept { title, text } => Some((&topic.name, title, text)),
            Memory::Deleted => None,
        })
        .collect()
}

/// Each memory as a line: `- <name>: <title>: <text>`.
fn whole(memories: &[(&Name, String, String)]) -> String {
    memories
        .iter()
        .map(|(name, title, text)| format!("- {name}: {title}: {text}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Each memory's line by title: `- <name>: <title>`.
fn titles(memories: &[(&Name, String, String)]) -> Vec<String> {
    memories
        .iter()
        .map(|(name, title, _)| format!("- {name}: {title}"))
        .collect()
}

/// `text` on one line: each control character a space.
fn one_line(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().map(|c| if c.is_control() { ' ' } else { c })
}

/// An item's line: `- <id>: <first link or nothing>  <text, cut>`.
fn item_line(item: &InboxItem) -> String {
    let link: String = one_line(item.links.first().map_or("", String::as_str)).collect();
    let text: String = one_line(&item.text).take(ITEM_TEXT).collect();
    format!("- {}: {link}  {text}", item.id)
}

/// The line that counts the `left` items not told.
fn more(left: usize) -> String {
    format!("…and {left} more: godel inbox list")
}

/// The most a section of `count` items takes beyond its items' lines.
fn least(header: &str, count: usize) -> usize {
    header.chars().count() + 1 + more(count).chars().count()
}

/// `header`, then each item's line while they fit in `room` characters,
/// and the count of the rest; none where there are no items or no room.
fn section(header: &str, items: &[InboxItem], room: usize) -> Option<String> {
    let reserve = more(items.len()).chars().count() + 1;
    let mut text = header.to_owned();
    let mut used = text.chars().count();
    if items.is_empty() || used + reserve > room {
        return None;
    }
    for (n, item) in items.iter().enumerate() {
        let line = item_line(item);
        let len = line.chars().count() + 1;
        let last = n + 1 == items.len();
        if used + len + if last { 0 } else { reserve } > room {
            text.push('\n');
            text.push_str(&more(items.len() - n));
            return Some(text);
        }
        text.push('\n');
        text.push_str(&line);
        used += len;
    }
    Some(text)
}

/// What the agent is told at a prompt: the inbox's `items` it was not told
/// yet, or none where there are none.
pub(crate) fn told_new(items: &[InboxItem]) -> Option<String> {
    section(NEW, items, LIMIT)
}

/// The rules, then the tasks and last report, then every memory if they fit,
/// and otherwise as many memories' names and titles as do: the session's own
/// first, then its project's under a line of their own; then the project's
/// inbox, whose header and count always keep their room.
pub fn told(session: &Session, named: Option<&Named>, held: &Held) -> String {
    let items = held.new_items();
    let limit = if items.is_empty() {
        LIMIT
    } else {
        LIMIT - 2 - least(INBOX, items.len())
    };
    let mut told = rules(session, named);
    remembered(&mut told, session, held, limit);
    let room = LIMIT.saturating_sub(told.chars().count() + 2);
    if let Some(inbox) = section(INBOX, &items, room) {
        told.push_str("\n\n");
        told.push_str(&inbox);
    }
    told
}

/// The tasks, last report and memories, joined to `told` within `limit`.
fn remembered(told: &mut String, session: &Session, held: &Held, limit: usize) {
    if let Some(entry) = &held.tasks {
        add(told, &format!("Your tasks: {}", entry.value), limit);
    }
    if let Some(entry) = &held.report {
        add(told, &format!("Your last report: {}", entry.value), limit);
    }
    let own = kept(held, session.path());
    // A session under `/` has no project, and so no project's memories.
    let shared = match session.project() {
        Some(project) => {
            let memories = kept(held, &project);
            let line = format!("Your project's memories (owner {project}):");
            Some((line, memories)).filter(|(_, memories)| !memories.is_empty())
        }
        None => None,
    };
    if own.is_empty() && shared.is_none() {
        return;
    }
    let mut sections = Vec::new();
    if !own.is_empty() {
        sections.push(format!("Your memories:\n{}", whole(&own)));
    }
    if let Some((line, memories)) = &shared {
        sections.push(format!("{line}\n{}", whole(memories)));
    }
    if add(told, &sections.join("\n\n"), limit) {
        return;
    }
    // The session's own header only over its own lines.
    if !own.is_empty() {
        add(
            told,
            &format!(
                "Your memories (owner {session}), by title. To read one: godel hub latest NAME --owner OWNER"
            ),
            limit,
        );
    }
    let mut lines = titles(&own);
    if let Some((line, memories)) = shared {
        lines.push(line);
        lines.extend(titles(&memories));
    }
    for line in lines {
        if told.chars().count() + line.chars().count() + 1 > limit {
            break;
        }
        told.push('\n');
        told.push_str(&line);
    }
}
