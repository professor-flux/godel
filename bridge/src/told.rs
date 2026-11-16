//! What the agent is told when a session starts: who it is, its rules, and
//! where to learn the rest. Every hub call is in the guide, so the start stays
//! short.

use wire::{Name, Path};

use crate::{Held, Memory, Named, Session};

/// The most a hook's text holds before the harness moves it to a file.
pub const LIMIT: usize = 10_000;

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

/// `text` joined to `told` if the two fit the limit.
fn add(told: &mut String, text: &str) -> bool {
    let fits = told.chars().count() + text.chars().count() + 2 <= LIMIT;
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

/// The rules, then the tasks and last report, then every memory if they fit,
/// and otherwise as many memories' names and titles as do: the session's own
/// first, then its project's under a line of their own.
pub fn told(session: &Session, named: Option<&Named>, held: &Held) -> String {
    let mut told = rules(session, named);
    if let Some(entry) = &held.tasks {
        add(&mut told, &format!("Your tasks: {}", entry.value));
    }
    if let Some(entry) = &held.report {
        add(&mut told, &format!("Your last report: {}", entry.value));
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
        return told;
    }
    let mut sections = Vec::new();
    if !own.is_empty() {
        sections.push(format!("Your memories:\n{}", whole(&own)));
    }
    if let Some((line, memories)) = &shared {
        sections.push(format!("{line}\n{}", whole(memories)));
    }
    if add(&mut told, &sections.join("\n\n")) {
        return told;
    }
    // The session's own header only over its own lines.
    if !own.is_empty() {
        add(
            &mut told,
            &format!(
                "Your memories (owner {session}), by title. To read one: godel hub latest NAME --owner OWNER"
            ),
        );
    }
    let mut lines = titles(&own);
    if let Some((line, memories)) = shared {
        lines.push(line);
        lines.extend(titles(&memories));
    }
    for line in lines {
        if told.chars().count() + line.chars().count() + 1 > LIMIT {
            break;
        }
        told.push('\n');
        told.push_str(&line);
    }
    told
}
