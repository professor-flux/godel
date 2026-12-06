//! The async calls, against a `Topics` that keeps its topics in memory.

use std::collections::BTreeMap;

use inbox::{
    Delivered, Error, Failed, Held, Intake, Item, ItemId, Refused, Source, Topics, add,
    dismiss_item, inbox_topic, intake_topic, mark_done, send_to, take_in,
};
use serde_json::Value;
use wire::{Name, Path, Topic};

/// What the fake hub was asked, in order.
#[derive(Debug, PartialEq)]
enum Call {
    Declare(Topic),
    Publish(Topic),
}

#[derive(Default)]
struct Memory {
    store: BTreeMap<Topic, Value>,
    calls: Vec<Call>,
    /// The 1-based publish that fails once, if any.
    fail_publish: Option<usize>,
    publishes: usize,
}

impl Topics for Memory {
    async fn declare(&mut self, topic: &Topic, schema: Value) -> Result<(), Failed> {
        assert_eq!(schema["kind"], "State", "a declared state");
        assert!(schema["shape"].is_object(), "a declared shape");
        self.calls.push(Call::Declare(topic.clone()));
        Ok(())
    }

    async fn publish(&mut self, topic: &Topic, value: Value) -> Result<(), Failed> {
        self.publishes += 1;
        if self.fail_publish == Some(self.publishes) {
            return Err(Failed("hub down".into()));
        }
        self.calls.push(Call::Publish(topic.clone()));
        self.store.insert(topic.clone(), value);
        Ok(())
    }

    async fn held(&mut self, under: &Path, prefix: &Name) -> Result<Held, Failed> {
        Ok(Held(
            self.store
                .iter()
                .filter(|(t, _)| t.owner.is_at_or_below(under) && t.name.is_at_or_below(prefix))
                .map(|(t, v)| (t.clone(), v.clone()))
                .collect(),
        ))
    }
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let waker = std::task::Waker::noop();
    let mut context = std::task::Context::from_waker(waker);
    loop {
        if let std::task::Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
    }
}

fn path(text: &str) -> Path {
    Path::parse(text).expect("a path")
}

fn id(text: &str) -> ItemId {
    ItemId::parse(text).expect("an item id")
}

fn item() -> Item {
    Item {
        source: Source::Terminal,
        text: "ask Riya".into(),
        links: vec![],
        received: 5,
    }
}

fn stored(memory: &Memory, topic: &Topic) -> Value {
    memory.store.get(topic).cloned().expect("a stored value")
}

fn intake_state(memory: &Memory, owner: &str, item_id: &str) -> Intake {
    serde_json::from_value(stored(memory, &intake_topic(&path(owner), &id(item_id))))
        .expect("an intake state")
}

#[test]
fn add_declares_then_publishes_unsorted() {
    let mut memory = Memory::default();
    block_on(add(&mut memory, &path("/me"), id("a"), item())).expect("added");
    let topic = intake_topic(&path("/me"), &id("a"));
    assert_eq!(
        memory.calls,
        [Call::Declare(topic.clone()), Call::Publish(topic)]
    );
    assert_eq!(intake_state(&memory, "/me", "a"), Intake::Unsorted(item()));
}

#[test]
fn take_in_twice_publishes_once() {
    let mut memory = Memory::default();
    assert!(block_on(take_in(&mut memory, &path("/tg"), &id("a"), item())).expect("taken"));
    assert!(!block_on(take_in(&mut memory, &path("/tg"), &id("a"), item())).expect("retaken"));
    let publishes = memory
        .calls
        .iter()
        .filter(|c| matches!(c, Call::Publish(_)))
        .count();
    assert_eq!(publishes, 1);
}

#[test]
fn send_to_publishes_in_order_and_declares_each_topic_first() {
    let mut memory = Memory::default();
    block_on(add(&mut memory, &path("/tg"), id("a"), item())).expect("added");
    memory.calls.clear();
    block_on(send_to(&mut memory, &id("a"), &path("/p"), 9)).expect("sent");
    let intake = intake_topic(&path("/tg"), &id("a"));
    let inbox = inbox_topic(&path("/p"), &id("a"));
    assert_eq!(
        memory.calls,
        [
            Call::Declare(intake.clone()),
            Call::Declare(inbox.clone()),
            Call::Publish(intake.clone()),
            Call::Publish(inbox.clone()),
            Call::Publish(intake),
        ]
    );
    assert_eq!(
        intake_state(&memory, "/tg", "a"),
        Intake::Sent { to: path("/p") }
    );
    assert_eq!(
        serde_json::from_value::<Delivered>(stored(&memory, &inbox)).expect("delivered"),
        Delivered::New {
            item: item(),
            sent: 9
        }
    );
}

#[test]
fn a_send_failing_after_sending_leaves_sending() {
    let mut memory = Memory::default();
    block_on(add(&mut memory, &path("/tg"), id("a"), item())).expect("added");
    // Publishes so far: 1 (the add). The send's first is the 2nd, its second the 3rd.
    memory.fail_publish = Some(3);
    let failed = block_on(send_to(&mut memory, &id("a"), &path("/p"), 9));
    assert_eq!(failed, Err(Error::Failed(Failed("hub down".into()))));
    assert_eq!(
        intake_state(&memory, "/tg", "a"),
        Intake::Sending {
            item: item(),
            to: path("/p")
        }
    );
    assert!(
        !memory
            .store
            .contains_key(&inbox_topic(&path("/p"), &id("a")))
    );

    assert_eq!(
        block_on(send_to(&mut memory, &id("a"), &path("/q"), 9)),
        Err(Error::Refused(Refused::SendingElsewhere { to: path("/p") }))
    );
    block_on(send_to(&mut memory, &id("a"), &path("/p"), 10)).expect("finished");
    assert_eq!(
        intake_state(&memory, "/tg", "a"),
        Intake::Sent { to: path("/p") }
    );
    assert!(
        memory
            .store
            .contains_key(&inbox_topic(&path("/p"), &id("a")))
    );
}

#[test]
fn dismiss_and_done_go_through_the_hub() {
    let mut memory = Memory::default();
    block_on(add(&mut memory, &path("/tg"), id("a"), item())).expect("added");
    block_on(add(&mut memory, &path("/tg"), id("b"), item())).expect("added");
    block_on(dismiss_item(&mut memory, &id("a"))).expect("dismissed");
    assert_eq!(intake_state(&memory, "/tg", "a"), Intake::Dismissed);
    block_on(send_to(&mut memory, &id("b"), &path("/p"), 1)).expect("sent");
    block_on(mark_done(&mut memory, &path("/p"), &id("b"))).expect("done");
    assert_eq!(
        serde_json::from_value::<Delivered>(stored(&memory, &inbox_topic(&path("/p"), &id("b"))))
            .expect("delivered"),
        Delivered::Done
    );
    let before = memory.calls.len();
    block_on(mark_done(&mut memory, &path("/p"), &id("b"))).expect("done again");
    assert_eq!(memory.calls.len(), before);
}

#[test]
fn refusals_publish_nothing() {
    let mut memory = Memory::default();
    block_on(add(&mut memory, &path("/tg"), id("a"), item())).expect("added");
    block_on(dismiss_item(&mut memory, &id("a"))).expect("dismissed");
    let before = memory.calls.len();
    assert_eq!(
        block_on(send_to(&mut memory, &id("a"), &path("/p"), 1)),
        Err(Error::Refused(Refused::NotUnsorted(id("a"))))
    );
    assert_eq!(
        block_on(send_to(&mut memory, &id("zz"), &path("/p"), 1)),
        Err(Error::Refused(Refused::NoItem(id("zz"))))
    );
    assert_eq!(
        block_on(dismiss_item(&mut memory, &id("a"))),
        Err(Error::Refused(Refused::NotUnsorted(id("a"))))
    );
    assert_eq!(
        block_on(mark_done(&mut memory, &path("/p"), &id("a"))),
        Err(Error::Refused(Refused::NotDelivered(id("a"))))
    );
    assert_eq!(memory.calls.len(), before);
}
