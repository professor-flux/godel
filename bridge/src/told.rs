//! What the agent is told when a session starts.

use crate::{Held, Memory, Session};

/// The most a hook's text holds before the harness moves it to a file.
pub const LIMIT: usize = 10_000;

/// The agent's rules, with the session's path filled in.
pub fn rules(session: &Session) -> String {
    format!(
        r#"You run in a godel session. Your space in the hub is {session}. Use these commands from your shell.

After a turn of real work, before you end it, publish a report. needs_you is what the user must do, or empty:
  godel hub publish {session}/report '{{"summary":"...","produced":"...","checks":"...","needs_you":"..."}}'

Keep your task list current, whole on each publish; a state is todo, doing, blocked or done:
  godel hub publish {session}/tasks '{{"tasks":[{{"title":"...","state":"todo"}}]}}'

When the user asks for the same thing twice, make it a fact and keep it current:
  godel hub declare {session}/facts/<name> '{{"kind":"State","shape":{{"type":"object"}}}}'
  godel hub publish {session}/facts/<name> '{{...}}'

Publish what lasts as a memory, one topic each:
  godel hub declare {session}/memory/<name> '{{"kind":"State","shape":{{"type":"object"}}}}'
  godel hub publish {session}/memory/<name> '{{"title":"...","text":"..."}}'

Delete a memory that is stale or repeated:
  godel hub publish {session}/memory/<name> '{{"deleted":true}}'

Never publish a secret."#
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
pub fn told(session: &Session, held: &Held) -> String {
    let mut told = rules(session);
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
        "Your memories, by title; read one with godel hub latest <topic>:",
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
