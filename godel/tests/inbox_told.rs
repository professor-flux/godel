//! The bridge reads what the inbox writes: every item the inbox core delivers
//! to a project reads, in the bridge, as the item it tells the agent.

#![allow(clippy::unwrap_used)]

use bridge::InboxItem;
use inbox::{Delivered, Item, ItemId, Source, inbox_topic};
use wire::Path;

#[test]
fn every_inbox_item_reads_as_the_item_the_bridge_tells() {
    let project = Path::parse("/p").unwrap();
    let id = ItemId::telegram(-77, 901);
    let topic = inbox_topic(&project, &id);
    let item = Item {
        source: Source::Telegram,
        text: "reel https://x.test/r".into(),
        links: vec!["https://x.test/r".into()],
        received: 1,
    };
    for (delivered, told) in [
        (
            Delivered::New {
                item: item.clone(),
                sent: 2,
            },
            true,
        ),
        (Delivered::Done, false),
    ] {
        // Every variant is named here, so a new one fails to build until it is.
        match &delivered {
            Delivered::New { .. } | Delivered::Done => {}
        }
        let written = serde_json::to_value(&delivered).unwrap();
        let read = InboxItem::read(&topic.name, &written);
        let expected = told.then(|| InboxItem {
            id: wire::Name::parse(id.as_str()).unwrap(),
            text: item.text.clone(),
            links: item.links.clone(),
        });
        assert_eq!(read, expected, "{written}");
    }
}
