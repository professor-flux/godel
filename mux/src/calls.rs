//! The mux's calls, described once.

use wire::{Call, Describe, Path, Topic};

use crate::arrange::Arrangement;
use crate::view::{Name, View};

/// The mux's five calls. The description is fixed, so it is always one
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
            "Adds a tab of the path at the end of the view, or leaves the view as it is when the tab is in it.",
        )
        .param::<String>("name", "the view's name, a segment")
        .param::<Path>("tab", "the path to open as a tab")
        .returns::<View>(),
        Call::new("close", "Removes the path's tab.")
            .param::<String>("name", "the view's name, a segment")
            .param::<Path>("tab", "the path whose tab to remove")
            .returns::<View>(),
        Call::new(
            "arrange",
            "Sets how the path's tab arranges its panes; null goes back to the default.",
        )
        .param::<String>("name", "the view's name, a segment")
        .param::<Path>("tab", "the path of the tab to arrange")
        .param::<Option<Arrangement>>(
            "arrangement",
            "the tiled, floating and hidden panes, all at or below the tab, or null",
        )
        .returns::<View>(),
    ];
    match Describe::new(calls) {
        Ok(describe) => describe,
        Err(e) => unreachable!("the mux's calls are a description: {e}"),
    }
}

/// The topic that keeps the view `name`: `mux-<name>` of owner `/`.
pub fn topic(name: &Name) -> Topic {
    match wire::Name::parse(&format!("mux-{name}")) {
        Ok(key) => Topic::new(Path::root(), key),
        Err(e) => unreachable!("a segment after a prefix is a segment: {e}"),
    }
}
