//! `hub-live-tokio` fills `Live` as `hub/docs/design.md` §4 defines it.

#![allow(clippy::unwrap_used)]

use std::num::NonZeroU64;

use hub::{End, Entry, Event, Heard, Listener, Live, Name, Path, Seq, Time, Topic, Version};
use hub_live_tokio::{BOUND, Broadcast};
use serde_json::json;

fn event(n: u64) -> Event {
    Event::Published {
        topic: Topic::new(Path::parse("/w/p").unwrap(), Name::parse("t").unwrap()),
        entry: Entry {
            seq: Seq(n),
            time: Time(0),
            version: Version(NonZeroU64::MIN),
            value: json!(n),
        },
    }
}

#[tokio::test]
async fn a_listener_hears_what_is_sent_after_it() {
    let live = Broadcast::new();
    // With no listener, a send does nothing.
    live.send(event(1));
    let mut listener = live.listen();
    live.send(event(2));
    assert_eq!(listener.next().await, Heard::Event(event(2)));
}

#[tokio::test]
async fn a_listener_past_the_bound_is_behind() {
    let live = Broadcast::new();
    let mut within = live.listen();
    for n in 0..BOUND as u64 {
        live.send(event(n));
    }
    assert_eq!(within.next().await, Heard::Event(event(0)));
    let mut past = live.listen();
    for n in 0..=BOUND as u64 {
        live.send(event(n));
    }
    assert_eq!(past.next().await, Heard::End(End::Behind));
}

#[tokio::test]
async fn a_listener_of_a_dropped_live_is_closed() {
    let live = Broadcast::new();
    let mut listener = live.listen();
    drop(live);
    assert_eq!(listener.next().await, Heard::End(End::Closed));
}
