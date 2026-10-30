//! The mux's calls, described once.

use wire::{Call, Describe, Path};

use crate::view::{Name, View};

/// The mux's four calls. The description is fixed, so it is always one
/// [`Describe::new`] accepts.
pub fn describe() -> Describe {
    let calls = vec![
        Call::new("view", "The view of that name; a view never opened has no tabs.")
            .param::<String>("name", "the view's name, a segment")
            .returns::<View>(),
        Call::new(
            "watch",
            "The view, then the view again after each change, until the mux or the caller ends it.",
        )
        .param::<String>("name", "the view's name, a segment")
        .streams::<View>(),
        Call::new(
            "open",
            "Adds a tab of the workspace at the end of the view, or leaves the view as it is when the tab is in it.",
        )
        .param::<String>("name", "the view's name, a segment")
        .param::<Path>("workspace", "the workspace to open as a tab")
        .returns::<View>(),
        Call::new("close", "Removes the workspace's tab.")
            .param::<String>("name", "the view's name, a segment")
            .param::<Path>("workspace", "the workspace whose tab to remove")
            .returns::<View>(),
    ];
    match Describe::new(calls) {
        Ok(describe) => describe,
        Err(e) => unreachable!("the mux's calls are a description: {e}"),
    }
}

/// The topic that keeps the view `name`: `/mux-<name>`.
pub fn topic(name: &Name) -> Path {
    match Path::parse(&format!("/mux-{name}")) {
        Ok(topic) => topic,
        Err(e) => unreachable!("a segment after a prefix is a segment: {e}"),
    }
}
