//! What a subscription sends of what is held.

use std::collections::{HashMap, HashSet};

use crate::{Event, Held, Seq, Topic, Version};

/// The held events a subscription from `after` sends, in `Seq` order: every
/// entry and removal held, and each version whose `Seq` is after `after`, or
/// that is its topic's newest, or that an entry sent names, so an entry, held
/// or live, never comes before its version's `Declared`.
pub(crate) fn view(held: Held, after: Option<Seq>) -> Vec<Event> {
    let Held {
        versions,
        entries,
        removals,
    } = held;
    let mut newest: HashMap<&Topic, Version> = HashMap::new();
    for (topic, current) in &versions {
        let at = newest.entry(topic).or_insert(current.version);
        *at = (*at).max(current.version);
    }
    let named: HashSet<(&Topic, Version)> = entries
        .iter()
        .map(|(topic, entry)| (topic, entry.version))
        .collect();
    let sent: Vec<bool> = versions
        .iter()
        .map(|(topic, current)| {
            after.is_some_and(|after| current.seq > after)
                || newest.get(topic) == Some(&current.version)
                || named.contains(&(topic, current.version))
        })
        .collect();

    let mut events: Vec<Event> = versions
        .into_iter()
        .zip(sent)
        .filter_map(|((topic, current), sent)| {
            sent.then_some(Event::Declared {
                seq: current.seq,
                topic,
                version: current.version,
                schema: current.schema,
            })
        })
        .chain(
            entries
                .into_iter()
                .map(|(topic, entry)| Event::Published { topic, entry }),
        )
        .chain(
            removals
                .into_iter()
                .map(|(topic, seq)| Event::Removed { seq, topic }),
        )
        .collect();
    events.sort_by_key(Event::seq);
    events
}
