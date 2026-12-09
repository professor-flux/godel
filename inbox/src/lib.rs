//! The inbox: items from outside the terminal wait until the user sends each
//! to a project.
//!
//! It holds nothing: its state is hub topics, `intake/<item>` under whoever
//! took the item in and `inbox/<item>` under the project it is sent to. The
//! core is pure transitions from what the hub holds to what to publish, and
//! one port, [`Topics`]. The contract is `inbox/docs/design.md`.

mod pure;

use std::future::Future;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use wire::{Name, Path, Segment, Topic, schema_of};

pub use pure::{dismiss, done, new_items, release, send, take, unsorted};

/// An item's id: one segment of a topic name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemId(String);

impl ItemId {
    /// The id `text`, or none where it is not a name segment.
    pub fn parse(text: &str) -> Option<ItemId> {
        Segment::new(text)
            .ok()
            .map(|s| ItemId(s.as_str().to_owned()))
    }

    /// A Telegram message's id, `tg-<chat>-<message>`; a negative chat id is
    /// written with `n`, so the id stays one segment and one word.
    pub fn telegram(chat: i64, message: i64) -> ItemId {
        let sign = if chat < 0 { "n" } else { "" };
        ItemId(format!("tg-{sign}{}-{message}", chat.unsigned_abs()))
    }

    /// An id drawn from eight random bytes: `t-` and sixteen hex digits.
    pub fn drawn(bytes: [u8; 8]) -> ItemId {
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        ItemId(format!("t-{hex}"))
    }

    /// The id as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn of(topic: &Topic, family: &str) -> Option<ItemId> {
        match topic.name.segments() {
            [first, id] if first.as_str() == family => ItemId::parse(id.as_str()),
            _ => None,
        }
    }

    fn of_intake(topic: &Topic) -> Option<ItemId> {
        ItemId::of(topic, INTAKE)
    }

    fn of_inbox(topic: &Topic) -> Option<ItemId> {
        ItemId::of(topic, INBOX)
    }
}

const INTAKE: &str = "intake";
const INBOX: &str = "inbox";

/// Where an item came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// A message to the user's Telegram bot.
    Telegram,
    /// `godel inbox add` by the user.
    Terminal,
    /// `godel inbox add` by an agent.
    Agent,
}

/// What the user wants to remember.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Item {
    /// Where it came from.
    pub source: Source,
    /// The text, or the caption.
    pub text: String,
    /// The URLs found in the text.
    pub links: Vec<String>,
    /// When it was received, in milliseconds since the epoch.
    pub received: u64,
}

/// An item as its taker keeps it: `intake/<item>`. On the wire it is
/// `{"unsorted": Item}`, `{"sending": {"item": Item, "to": "/p"}}`,
/// `{"sent": {"to": "/p"}}` or `{"dismissed": {}}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(from = "IntakeShape", into = "IntakeShape")]
#[schemars(with = "IntakeShape")]
pub enum Intake {
    /// Waiting to be sorted.
    Unsorted(Item),
    /// Being sent to a project, which may or may not hold it yet.
    Sending {
        /// The item.
        item: Item,
        /// The project it goes to.
        to: Path,
    },
    /// Delivered to a project.
    Sent {
        /// The project.
        to: Path,
    },
    /// Put aside.
    Dismissed,
}

/// `Intake` as it is written: a reader in another part parses these tags.
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(rename = "Intake")]
enum IntakeShape {
    Unsorted(Item),
    Sending { item: Item, to: Path },
    Sent { to: Path },
    Dismissed {},
}

impl From<IntakeShape> for Intake {
    fn from(shape: IntakeShape) -> Intake {
        match shape {
            IntakeShape::Unsorted(item) => Intake::Unsorted(item),
            IntakeShape::Sending { item, to } => Intake::Sending { item, to },
            IntakeShape::Sent { to } => Intake::Sent { to },
            IntakeShape::Dismissed {} => Intake::Dismissed,
        }
    }
}

impl From<Intake> for IntakeShape {
    fn from(intake: Intake) -> IntakeShape {
        match intake {
            Intake::Unsorted(item) => IntakeShape::Unsorted(item),
            Intake::Sending { item, to } => IntakeShape::Sending { item, to },
            Intake::Sent { to } => IntakeShape::Sent { to },
            Intake::Dismissed => IntakeShape::Dismissed {},
        }
    }
}

impl Intake {
    /// The item, while it is still to sort.
    pub fn item(&self) -> Option<&Item> {
        match self {
            Intake::Unsorted(item) | Intake::Sending { item, .. } => Some(item),
            Intake::Sent { .. } | Intake::Dismissed => None,
        }
    }
}

/// An item as its project keeps it: `inbox/<item>`. On the wire it is
/// `{"new": {"item": Item, "sent": 1}}` or `{"done": {}}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(from = "DeliveredShape", into = "DeliveredShape")]
#[schemars(with = "DeliveredShape")]
pub enum Delivered {
    /// Sent, and not yet used.
    New {
        /// The item.
        item: Item,
        /// When it was sent, in milliseconds since the epoch.
        sent: u64,
    },
    /// Used.
    Done,
}

/// `Delivered` as it is written.
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(rename = "Delivered")]
enum DeliveredShape {
    New { item: Item, sent: u64 },
    Done {},
}

impl From<DeliveredShape> for Delivered {
    fn from(shape: DeliveredShape) -> Delivered {
        match shape {
            DeliveredShape::New { item, sent } => Delivered::New { item, sent },
            DeliveredShape::Done {} => Delivered::Done,
        }
    }
}

impl From<Delivered> for DeliveredShape {
    fn from(delivered: Delivered) -> DeliveredShape {
        match delivered {
            Delivered::New { item, sent } => DeliveredShape::New { item, sent },
            Delivered::Done => DeliveredShape::Done {},
        }
    }
}

fn topic(owner: &Path, family: &str, id: &ItemId) -> Topic {
    match Name::new([family, id.as_str()]) {
        Ok(name) => Topic::new(owner.clone(), name),
        // `family` is a segment and so is an id.
        Err(_) => unreachable!("a family and an id are segments"),
    }
}

/// The label of the intake's process, the plain process directly under `/`:
/// setup starts it so labelled, and the screen finds it by it.
pub const INTAKE_LABEL: &str = "inbox";

/// `owner`'s topic for the item `id`: `intake/<id>`.
pub fn intake_topic(owner: &Path, id: &ItemId) -> Topic {
    topic(owner, INTAKE, id)
}

/// `project`'s topic for the item `id`: `inbox/<id>`.
pub fn inbox_topic(project: &Path, id: &ItemId) -> Topic {
    topic(project, INBOX, id)
}

fn state(shape: Value) -> Value {
    json!({"kind": "State", "shape": shape})
}

/// `intake/<id>` and the schema it is declared with.
pub fn declares_intake(owner: &Path, id: &ItemId) -> (Topic, Value) {
    (intake_topic(owner, id), state(schema_of::<Intake>()))
}

/// `inbox/<id>` and the schema it is declared with.
pub fn declares_inbox(project: &Path, id: &ItemId) -> (Topic, Value) {
    (inbox_topic(project, id), state(schema_of::<Delivered>()))
}

/// What the hub holds under the names read: each topic and its latest value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Held(pub Vec<(Topic, Value)>);

/// Why a transition is refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// No such item is held.
    #[error("no item {}", .0.as_str())]
    NoItem(ItemId),
    /// The item is already sorted.
    #[error("item {} is already sorted", .0.as_str())]
    NotUnsorted(ItemId),
    /// A send to another project was cut short; finish it first.
    #[error("finish sending to {to} first")]
    SendingElsewhere {
        /// The project the cut send goes to.
        to: Path,
    },
    /// The project holds no such item.
    #[error("the project holds no item {}", .0.as_str())]
    NotDelivered(ItemId),
    /// The item is not being sent, so there is no send to release.
    #[error("item {} is not being sent", .0.as_str())]
    NotSending(ItemId),
}

/// A call to the hub that did not complete.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Failed(pub String);

/// The inbox's reach into the hub, as its caller.
pub trait Topics: Send {
    /// Declares `topic` with `schema`; the same shape changes nothing.
    fn declare(
        &mut self,
        topic: &Topic,
        schema: Value,
    ) -> impl Future<Output = Result<(), Failed>> + Send;

    /// Publishes `value` to `topic`.
    fn publish(
        &mut self,
        topic: &Topic,
        value: Value,
    ) -> impl Future<Output = Result<(), Failed>> + Send;

    /// Every topic of every owner at or below `under` whose name is at or
    /// below `prefix`, with its latest value.
    fn held(
        &mut self,
        under: &Path,
        prefix: &Name,
    ) -> impl Future<Output = Result<Held, Failed>> + Send;
}

/// Why a call did not complete.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The transition does not apply.
    #[error(transparent)]
    Refused(#[from] Refused),
    /// The hub did not answer.
    #[error(transparent)]
    Failed(#[from] Failed),
}

fn family(text: &str) -> Name {
    match Name::parse(text) {
        Ok(name) => name,
        Err(_) => unreachable!("a family is a name"),
    }
}

/// What `topic` is declared with: `declares_intake` or `declares_inbox`.
fn declared_as(topic: &Topic) -> Result<Value, Failed> {
    if let Some(id) = ItemId::of_inbox(topic) {
        return Ok(declares_inbox(&topic.owner, &id).1);
    }
    match ItemId::of_intake(topic) {
        Some(id) => Ok(declares_intake(&topic.owner, &id).1),
        None => Err(Failed(format!("{topic:?} is not a topic of the inbox"))),
    }
}

/// Declares every topic, then publishes in order, stopping at the first
/// failure.
async fn write<T: Topics>(t: &mut T, out: Vec<(Topic, Value)>) -> Result<(), Failed> {
    let mut declared: Vec<&Topic> = Vec::new();
    for (topic, _) in &out {
        if !declared.contains(&topic) {
            t.declare(topic, declared_as(topic)?).await?;
            declared.push(topic);
        }
    }
    for (topic, value) in out {
        t.publish(&topic, value).await?;
    }
    Ok(())
}

async fn held_both<T: Topics>(t: &mut T, under: &Path) -> Result<Held, Failed> {
    let mut held = t.held(under, &family(INTAKE)).await?;
    held.0.extend(t.held(under, &family(INBOX)).await?.0);
    Ok(held)
}

/// Takes `item` in as `caller`'s `id`.
pub async fn add<T: Topics>(t: &mut T, caller: &Path, id: ItemId, item: Item) -> Result<(), Error> {
    take_in(t, caller, &id, item).await.map(|_| ())
}

/// Takes `item` in as `owner`'s `id`; false where nothing was new.
pub async fn take_in<T: Topics>(
    t: &mut T,
    owner: &Path,
    id: &ItemId,
    item: Item,
) -> Result<bool, Error> {
    let held = t.held(owner, &family(INTAKE)).await?;
    let out = take(&held, owner, id, item);
    let fresh = !out.is_empty();
    write(t, out).await?;
    Ok(fresh)
}

/// Sends `id` to the project `to`.
pub async fn send_to<T: Topics>(t: &mut T, id: &ItemId, to: &Path, now: u64) -> Result<(), Error> {
    let held = held_both(t, &Path::root()).await?;
    let out = send(&held, id, to, now)?;
    Ok(write(t, out).await?)
}

/// Dismisses `id`.
pub async fn dismiss_item<T: Topics>(t: &mut T, id: &ItemId) -> Result<(), Error> {
    let held = t.held(&Path::root(), &family(INTAKE)).await?;
    let out = dismiss(&held, id)?;
    Ok(write(t, out).await?)
}

/// Returns the `Sending` item `id` to `Unsorted`; the caller has seen that
/// its project is no longer in the tree.
pub async fn release_item<T: Topics>(t: &mut T, id: &ItemId) -> Result<(), Error> {
    let held = t.held(&Path::root(), &family(INTAKE)).await?;
    let out = release(&held, id)?;
    Ok(write(t, out).await?)
}

/// Marks `project`'s item `id` done.
pub async fn mark_done<T: Topics>(t: &mut T, project: &Path, id: &ItemId) -> Result<(), Error> {
    let held = t.held(project, &family(INBOX)).await?;
    let out = done(&held, project, id)?;
    Ok(write(t, out).await?)
}
