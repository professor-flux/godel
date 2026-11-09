//! What the agent is told when a session starts: who it is, its rules, and
//! where to learn the rest. Every hub call is in the guide, so the start stays
//! short.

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

/// The rules, then the tasks and last report, then every memory if they fit,
/// and otherwise as many memories' topics and titles as do.
pub fn told(session: &Session, named: Option<&Named>, held: &Held) -> String {
    let mut told = rules(session, named);
    if let Some(entry) = &held.tasks {
        add(&mut told, &format!("Your tasks: {}", entry.value));
    }
    if let Some(entry) = &held.report {
        add(&mut told, &format!("Your last report: {}", entry.value));
    }
    let memories: Vec<_> = held
        .memories
        .iter()
        .filter_map(|(topic, value)| match Memory::read(value)? {
            Memory::Kept { title, text } => Some((topic, title, text)),
            Memory::Deleted => None,
        })
        .collect();
    if memories.is_empty() {
        return told;
    }
    let whole: Vec<_> = memories
        .iter()
        .map(|(topic, title, text)| format!("- {topic}: {title}: {text}"))
        .collect();
    if add(&mut told, &format!("Your memories:\n{}", whole.join("\n"))) {
        return told;
    }
    add(
        &mut told,
        "Your memories, by title. To read one: godel hub latest TOPIC",
    );
    for (topic, title, _) in &memories {
        let line = format!("- {topic}: {title}");
        if told.chars().count() + line.chars().count() + 1 > LIMIT {
            break;
        }
        told.push('\n');
        told.push_str(&line);
    }
    told
}
