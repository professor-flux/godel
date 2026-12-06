//! The inbox's transitions, as functions from what is held to what to publish.

use inbox::{
    Held, Intake, Item, ItemId, Refused, Source, declares_inbox, declares_intake, dismiss, done,
    inbox_topic, intake_topic, new_items, release, send, take, unsorted,
};
use serde_json::{Value, json};
use wire::Path;

fn path(text: &str) -> Path {
    Path::parse(text).expect("a path")
}

fn id(text: &str) -> ItemId {
    ItemId::parse(text).expect("an item id")
}

fn item(text: &str, received: u64) -> Item {
    Item {
        source: Source::Telegram,
        text: text.into(),
        links: vec!["https://x.test/a".into()],
        received,
    }
}

fn value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).expect("a value")
}

fn intake_at(owner: &str, item_id: &str, state: &Intake) -> (wire::Topic, Value) {
    (intake_topic(&path(owner), &id(item_id)), value(state))
}

fn inbox_at(project: &str, item_id: &str, state: &inbox::Delivered) -> (wire::Topic, Value) {
    (inbox_topic(&path(project), &id(item_id)), value(state))
}

#[test]
fn a_send_delivers_before_it_marks() {
    let it = item("reel", 5);
    let held = Held(vec![intake_at("/tg", "a", &Intake::Unsorted(it.clone()))]);
    let out = send(&held, &id("a"), &path("/p"), 99).expect("sent");
    assert_eq!(
        out,
        vec![
            intake_at(
                "/tg",
                "a",
                &Intake::Sending {
                    item: it.clone(),
                    to: path("/p")
                }
            ),
            inbox_at("/p", "a", &inbox::Delivered::New { item: it, sent: 99 }),
            intake_at("/tg", "a", &Intake::Sent { to: path("/p") }),
        ]
    );
    for (topic, _) in &out {
        let (declared, schema) = if topic.name.to_string().starts_with("intake/") {
            declares_intake(&topic.owner, &id("a"))
        } else {
            declares_inbox(&topic.owner, &id("a"))
        };
        assert_eq!(&declared, topic);
        assert_eq!(schema["kind"], "State");
    }
}

#[test]
fn a_cut_send_finishes_to_the_same_project() {
    let it = item("reel", 5);
    let held = Held(vec![intake_at(
        "/tg",
        "a",
        &Intake::Sending {
            item: it.clone(),
            to: path("/p"),
        },
    )]);
    assert_eq!(
        send(&held, &id("a"), &path("/p"), 7).expect("finished"),
        vec![
            inbox_at("/p", "a", &inbox::Delivered::New { item: it, sent: 7 }),
            intake_at("/tg", "a", &Intake::Sent { to: path("/p") }),
        ]
    );
    assert_eq!(
        send(&held, &id("a"), &path("/q"), 7),
        Err(Refused::SendingElsewhere { to: path("/p") })
    );
}

#[test]
fn a_repeated_send_changes_nothing() {
    let it = item("reel", 5);
    let held = Held(vec![
        intake_at(
            "/tg",
            "a",
            &Intake::Sending {
                item: it.clone(),
                to: path("/p"),
            },
        ),
        inbox_at("/p", "a", &inbox::Delivered::New { item: it, sent: 1 }),
    ]);
    assert_eq!(
        send(&held, &id("a"), &path("/p"), 50).expect("finished"),
        vec![intake_at("/tg", "a", &Intake::Sent { to: path("/p") })]
    );
}

#[test]
fn a_done_item_is_not_sent_again() {
    let held = Held(vec![
        intake_at(
            "/tg",
            "a",
            &Intake::Sending {
                item: item("reel", 5),
                to: path("/p"),
            },
        ),
        inbox_at("/p", "a", &inbox::Delivered::Done),
    ]);
    assert_eq!(
        send(&held, &id("a"), &path("/p"), 50).expect("finished"),
        vec![intake_at("/tg", "a", &Intake::Sent { to: path("/p") })]
    );
}

#[test]
fn send_of_a_sent_item_is_refused() {
    let held = Held(vec![intake_at(
        "/tg",
        "a",
        &Intake::Sent { to: path("/p") },
    )]);
    assert_eq!(
        send(&held, &id("a"), &path("/q"), 1),
        Err(Refused::NotUnsorted(id("a")))
    );
    assert_eq!(
        send(&Held(vec![]), &id("a"), &path("/q"), 1),
        Err(Refused::NoItem(id("a")))
    );
}

#[test]
fn a_sorted_item_is_not_taken_again() {
    let held = Held(vec![intake_at(
        "/tg",
        "a",
        &Intake::Sent { to: path("/p") },
    )]);
    assert!(take(&held, &path("/tg"), &id("a"), item("reel", 5)).is_empty());
}

#[test]
fn a_retaken_update_writes_nothing_new() {
    let it = item("reel", 5);
    let held = Held(vec![intake_at("/tg", "a", &Intake::Unsorted(it.clone()))]);
    assert!(take(&held, &path("/tg"), &id("a"), it.clone()).is_empty());
    assert_eq!(
        take(&Held(vec![]), &path("/tg"), &id("a"), it.clone()),
        vec![intake_at("/tg", "a", &Intake::Unsorted(it))]
    );
}

#[test]
fn dismiss_marks_dismissed() {
    let held = Held(vec![intake_at(
        "/tg",
        "a",
        &Intake::Unsorted(item("reel", 5)),
    )]);
    assert_eq!(
        dismiss(&held, &id("a")).expect("dismissed"),
        vec![intake_at("/tg", "a", &Intake::Dismissed)]
    );
    assert_eq!(
        dismiss(&Held(vec![]), &id("a")),
        Err(Refused::NoItem(id("a")))
    );
}

#[test]
fn a_sending_item_cannot_be_dismissed() {
    let held = Held(vec![intake_at(
        "/tg",
        "a",
        &Intake::Sending {
            item: item("reel", 5),
            to: path("/p"),
        },
    )]);
    assert_eq!(
        dismiss(&held, &id("a")),
        Err(Refused::SendingElsewhere { to: path("/p") })
    );
}

#[test]
fn release_returns_a_sending_item_to_unsorted() {
    let it = item("reel", 5);
    let held = Held(vec![intake_at(
        "/tg",
        "a",
        &Intake::Sending {
            item: it.clone(),
            to: path("/p"),
        },
    )]);
    assert_eq!(
        release(&held, &id("a")).expect("released"),
        vec![intake_at("/tg", "a", &Intake::Unsorted(it))]
    );
}

#[test]
fn release_of_any_other_state_is_refused() {
    for state in [
        Intake::Unsorted(item("reel", 5)),
        Intake::Sent { to: path("/p") },
        Intake::Dismissed,
    ] {
        let held = Held(vec![intake_at("/tg", "a", &state)]);
        assert_eq!(
            release(&held, &id("a")),
            Err(Refused::NotSending(id("a"))),
            "{state:?}"
        );
    }
    assert_eq!(
        release(&Held(vec![]), &id("a")),
        Err(Refused::NoItem(id("a")))
    );
}

#[test]
fn done_marks_done() {
    let it = item("reel", 5);
    let held = Held(vec![inbox_at(
        "/p",
        "a",
        &inbox::Delivered::New { item: it, sent: 1 },
    )]);
    assert_eq!(
        done(&held, &path("/p"), &id("a")).expect("done"),
        vec![inbox_at("/p", "a", &inbox::Delivered::Done)]
    );
}

#[test]
fn done_of_a_done_item_publishes_nothing() {
    let held = Held(vec![inbox_at("/p", "a", &inbox::Delivered::Done)]);
    assert_eq!(done(&held, &path("/p"), &id("a")), Ok(vec![]));
}

#[test]
fn done_of_a_missing_item_is_refused() {
    let held = Held(vec![inbox_at("/q", "a", &inbox::Delivered::Done)]);
    assert_eq!(
        done(&held, &path("/p"), &id("a")),
        Err(Refused::NotDelivered(id("a")))
    );
}

#[test]
fn unsorted_lists_newest_first_and_skips_sorted() {
    let held = Held(vec![
        intake_at("/tg", "old", &Intake::Unsorted(item("old", 1))),
        intake_at("/tg", "new", &Intake::Unsorted(item("new", 9))),
        intake_at(
            "/me",
            "mid",
            &Intake::Sending {
                item: item("mid", 5),
                to: path("/p"),
            },
        ),
        intake_at("/tg", "gone", &Intake::Dismissed),
        intake_at("/tg", "sent", &Intake::Sent { to: path("/p") }),
    ]);
    let ids: Vec<String> = unsorted(&held)
        .into_iter()
        .map(|(_, i, _)| i.as_str().to_owned())
        .collect();
    assert_eq!(ids, ["new", "mid", "old"]);
    assert_eq!(unsorted(&held)[1].0, path("/me"));
}

#[test]
fn new_items_are_only_the_projects() {
    let new = |text: &str, sent| inbox::Delivered::New {
        item: item(text, 0),
        sent,
    };
    let held = Held(vec![
        inbox_at("/p", "late", &new("late", 9)),
        inbox_at("/p", "early", &new("early", 2)),
        inbox_at("/p", "done", &inbox::Delivered::Done),
        inbox_at("/q", "other", &new("other", 1)),
        (
            intake_topic(&path("/p"), &id("x")),
            value(&Intake::Unsorted(item("x", 1))),
        ),
        (inbox_topic(&path("/p"), &id("junk")), json!({"unknown": 1})),
    ]);
    let ids: Vec<String> = new_items(&held, &path("/p"))
        .into_iter()
        .map(|(i, _)| i.as_str().to_owned())
        .collect();
    assert_eq!(ids, ["early", "late"]);
}

#[test]
fn item_ids_are_name_segments() {
    assert_eq!(ItemId::telegram(77, 901).as_str(), "tg-77-901");
    assert_eq!(ItemId::telegram(-100123, 9).as_str(), "tg-n100123-9");
    assert_eq!(ItemId::parse("a/b"), None);
    assert_eq!(ItemId::parse(""), None);
    let drawn = ItemId::drawn([0xab, 0, 1, 2, 3, 4, 5, 255]);
    assert_eq!(drawn.as_str(), "t-ab000102030405ff");
    assert_eq!(
        intake_topic(&path("/tg"), &id("a")).name.to_string(),
        "intake/a"
    );
    assert_eq!(
        inbox_topic(&path("/p"), &id("a")).name.to_string(),
        "inbox/a"
    );
}

#[test]
fn the_json_shapes_are_tagged() {
    let it = item("t", 3);
    assert_eq!(
        value(&Intake::Unsorted(it.clone()))["unsorted"]["source"],
        "telegram"
    );
    assert_eq!(
        value(&Intake::Sending {
            item: it.clone(),
            to: path("/p")
        })["sending"]["to"],
        "/p"
    );
    assert_eq!(
        value(&Intake::Sent { to: path("/p") }),
        json!({"sent": {"to": "/p"}})
    );
    assert_eq!(value(&Intake::Dismissed), json!({"dismissed": {}}));
    assert_eq!(value(&inbox::Delivered::Done), json!({"done": {}}));
    assert_eq!(
        value(&inbox::Delivered::New { item: it, sent: 1 })["new"]["sent"],
        1
    );
}

#[test]
fn declared_shapes_describe_the_wire_tags() {
    let (_, intake) = declares_intake(&path("/tg"), &id("a"));
    assert_eq!(intake["kind"], "State");
    let text = intake["shape"].to_string();
    for tag in ["unsorted", "sending", "sent", "dismissed"] {
        assert!(text.contains(&format!("\"{tag}\"")), "{tag} in {text}");
    }
    let (_, delivered) = declares_inbox(&path("/p"), &id("a"));
    let text = delivered["shape"].to_string();
    assert!(
        text.contains("\"new\"") && text.contains("\"done\""),
        "{text}"
    );
}
