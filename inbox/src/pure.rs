//! The transitions: from what the hub holds to what to publish, in order.

use serde_json::Value;
use wire::{Path, Topic};

use crate::{Delivered, Held, Intake, Item, ItemId, Refused, inbox_topic, intake_topic};

fn json<T: serde::Serialize>(value: &T) -> Value {
    // These types hold strings, numbers and paths, which always serialize.
    serde_json::to_value(value).unwrap_or(Value::Null)
}

impl Held {
    /// The latest value held under `topic`.
    fn at(&self, topic: &Topic) -> Option<&Value> {
        self.0.iter().find(|(t, _)| t == topic).map(|(_, v)| v)
    }

    /// The owner and state of the item `id`, whichever owner holds it.
    fn intake_of(&self, id: &ItemId) -> Option<(Path, Intake)> {
        self.0.iter().find_map(|(topic, value)| {
            (ItemId::of_intake(topic).as_ref() == Some(id)).then_some(())?;
            Some((
                topic.owner.clone(),
                serde_json::from_value(value.clone()).ok()?,
            ))
        })
    }

    fn delivered(&self, project: &Path, id: &ItemId) -> Option<Delivered> {
        serde_json::from_value(self.at(&inbox_topic(project, id))?.clone()).ok()
    }
}

/// What to publish to take `item` in as `owner`'s `id`: its `Unsorted` state,
/// or nothing where `owner` already holds the id in any state.
pub fn take(held: &Held, owner: &Path, id: &ItemId, item: Item) -> Vec<(Topic, Value)> {
    let topic = intake_topic(owner, id);
    if held.at(&topic).is_some() {
        return Vec::new();
    }
    vec![(topic, json(&Intake::Unsorted(item)))]
}

/// What to publish to send `id` to the project `to` at `now`: `Sending`, the
/// project's `New` where it holds nothing for the id yet, then `Sent`. An item
/// already `Sending` finishes to the same project only.
pub fn send(held: &Held, id: &ItemId, to: &Path, now: u64) -> Result<Vec<(Topic, Value)>, Refused> {
    let (owner, state) = held
        .intake_of(id)
        .ok_or_else(|| Refused::NoItem(id.clone()))?;
    let intake = intake_topic(&owner, id);
    let mut out = Vec::new();
    let item = match state {
        Intake::Unsorted(item) => {
            let sending = Intake::Sending {
                item: item.clone(),
                to: to.clone(),
            };
            out.push((intake.clone(), json(&sending)));
            item
        }
        Intake::Sending { item, to: sending } if &sending == to => item,
        Intake::Sending { to: sending, .. } => {
            return Err(Refused::SendingElsewhere { to: sending });
        }
        Intake::Sent { .. } | Intake::Dismissed => return Err(Refused::NotUnsorted(id.clone())),
    };
    if held.delivered(to, id).is_none() {
        out.push((
            inbox_topic(to, id),
            json(&Delivered::New { item, sent: now }),
        ));
    }
    out.push((intake, json(&Intake::Sent { to: to.clone() })));
    Ok(out)
}

/// What to publish to dismiss the unsorted item `id`.
pub fn dismiss(held: &Held, id: &ItemId) -> Result<Vec<(Topic, Value)>, Refused> {
    match held.intake_of(id) {
        None => Err(Refused::NoItem(id.clone())),
        Some((owner, Intake::Unsorted(_))) => {
            Ok(vec![(intake_topic(&owner, id), json(&Intake::Dismissed))])
        }
        Some((_, Intake::Sending { to, .. })) => Err(Refused::SendingElsewhere { to }),
        Some(_) => Err(Refused::NotUnsorted(id.clone())),
    }
}

/// What to publish to return the `Sending` item `id` to `Unsorted`. A caller
/// releases only an item whose project is no longer in the tree.
pub fn release(held: &Held, id: &ItemId) -> Result<Vec<(Topic, Value)>, Refused> {
    match held.intake_of(id) {
        None => Err(Refused::NoItem(id.clone())),
        Some((owner, Intake::Sending { item, .. })) => Ok(vec![(
            intake_topic(&owner, id),
            json(&Intake::Unsorted(item)),
        )]),
        Some(_) => Err(Refused::NotSending(id.clone())),
    }
}

/// What to publish to mark `project`'s item `id` done: nothing where it
/// already is.
pub fn done(held: &Held, project: &Path, id: &ItemId) -> Result<Vec<(Topic, Value)>, Refused> {
    match held.delivered(project, id) {
        None => Err(Refused::NotDelivered(id.clone())),
        Some(Delivered::Done) => Ok(Vec::new()),
        Some(Delivered::New { .. }) => Ok(vec![(inbox_topic(project, id), json(&Delivered::Done))]),
    }
}

/// The items still to sort, `Unsorted` and `Sending`, newest received first.
pub fn unsorted(held: &Held) -> Vec<(Path, ItemId, Intake)> {
    let mut found: Vec<(Path, ItemId, Intake)> = held
        .0
        .iter()
        .filter_map(|(topic, value)| {
            let id = ItemId::of_intake(topic)?;
            let state: Intake = serde_json::from_value(value.clone()).ok()?;
            state.item()?;
            Some((topic.owner.clone(), id, state))
        })
        .collect();
    let received = |s: &Intake| s.item().map_or(0, |i| i.received);
    found.sort_by(|a, b| {
        received(&b.2)
            .cmp(&received(&a.2))
            .then_with(|| a.1.cmp(&b.1))
    });
    found
}

/// `project`'s `New` items, oldest sent first.
pub fn new_items(held: &Held, project: &Path) -> Vec<(ItemId, Item)> {
    let mut found: Vec<(ItemId, Item, u64)> = held
        .0
        .iter()
        .filter(|(topic, _)| &topic.owner == project)
        .filter_map(|(topic, value)| {
            let id = ItemId::of_inbox(topic)?;
            match serde_json::from_value(value.clone()).ok()? {
                Delivered::New { item, sent } => Some((id, item, sent)),
                Delivered::Done => None,
            }
        })
        .collect();
    found.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(&b.0)));
    found.into_iter().map(|(id, item, _)| (id, item)).collect()
}
