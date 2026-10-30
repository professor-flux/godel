//! A fake of where the tree is kept, on a shared lock: it can be set
//! unreachable, slow, or holding any entry, and logs every call it takes.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::Value;
use workspaces::ports::{Entry, Published, Reached, Tree};

/// A call the fake took.
#[derive(Clone, Debug, PartialEq)]
pub enum Call {
    Latest,
    Declare(Value),
    Publish(Value),
}

/// What the fake holds; cloning the fake shares it.
#[derive(Debug, Default)]
pub struct Held {
    /// The latest entry, if any.
    pub entry: Option<Entry>,
    /// The version and shape last declared.
    pub declared: Option<(u64, Value)>,
    /// Whether it takes calls; one that does not answers `Unreachable`.
    pub unreachable: bool,
    /// A shape declared by another writer, which the tree does not fit:
    /// while it is the one declared, a publish is `Unreachable`.
    pub foreign: Option<Value>,
    /// How long it takes to answer each call it takes.
    pub delay: Duration,
    /// Every call it took, in order.
    pub calls: Vec<Call>,
}

#[derive(Clone, Debug, Default)]
pub struct FakeTree(Arc<Mutex<Held>>);

impl FakeTree {
    /// A fake holding nothing, never declared, that takes every call at once.
    pub fn new() -> FakeTree {
        FakeTree::default()
    }

    /// A fake holding `value` at `version`, of `shape`.
    pub fn holding(version: u64, shape: Value, value: Value) -> FakeTree {
        let fake = FakeTree::new();
        fake.held().entry = Some(Entry {
            version,
            shape: shape.clone(),
            value,
        });
        fake.held().declared = Some((version, shape));
        fake
    }

    pub fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap()
    }

    pub fn set_unreachable(&self, unreachable: bool) {
        self.held().unreachable = unreachable;
    }

    /// Forgets what was declared, as a hub whose store was replaced.
    pub fn forget(&self) {
        self.held().declared = None;
    }

    /// Takes a newer shape and `value`, as another writer's declare and
    /// publish while the daemon runs.
    pub fn declared_over(&self, shape: Value, value: Value) {
        let mut held = self.held();
        let version = held.declared.as_ref().map_or(1, |(v, _)| v + 1);
        held.declared = Some((version, shape.clone()));
        held.entry = Some(Entry {
            version,
            shape: shape.clone(),
            value,
        });
        held.foreign = Some(shape);
    }

    pub fn set_delay(&self, delay: Duration) {
        self.held().delay = delay;
    }

    /// The value of the latest entry.
    pub fn value(&self) -> Option<Value> {
        self.held().entry.as_ref().map(|e| e.value.clone())
    }

    pub fn calls(&self) -> Vec<Call> {
        self.held().calls.clone()
    }

    /// Every value published, in order.
    pub fn published(&self) -> Vec<Value> {
        self.calls()
            .into_iter()
            .filter_map(|c| match c {
                Call::Publish(value) => Some(value),
                _ => None,
            })
            .collect()
    }

    /// Takes `call` after its delay, unless it is unreachable then.
    async fn take(&self, call: Call) -> bool {
        let delay = self.held().delay;
        tokio::time::sleep(delay).await;
        let mut held = self.held();
        if held.unreachable {
            return false;
        }
        held.calls.push(call);
        true
    }
}

impl Tree for FakeTree {
    async fn latest(&self, _within: Duration) -> Reached<Option<Entry>> {
        if !self.take(Call::Latest).await {
            return Reached::Unreachable;
        }
        Reached::Yes(self.held().entry.clone())
    }

    async fn declare(&self, shape: &Value, _within: Duration) -> Reached<u64> {
        if !self.take(Call::Declare(shape.clone())).await {
            return Reached::Unreachable;
        }
        let mut held = self.held();
        let version = held.declared.as_ref().map_or(1, |(v, _)| v + 1);
        held.declared = Some((version, shape.clone()));
        Reached::Yes(version)
    }

    async fn publish(&self, value: &Value, _within: Duration) -> Reached<Published> {
        if !self.take(Call::Publish(value.clone())).await {
            return Reached::Unreachable;
        }
        let mut held = self.held();
        let Some((version, shape)) = held.declared.clone() else {
            return Reached::Yes(Published::Undeclared);
        };
        if held.foreign.as_ref() == Some(&shape) {
            return Reached::Unreachable;
        }
        held.entry = Some(Entry {
            version,
            shape,
            value: value.clone(),
        });
        Reached::Yes(Published::Taken)
    }

    async fn answers(&self) {
        while self.held().unreachable {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}
