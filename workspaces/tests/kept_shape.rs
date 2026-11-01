//! The kept tree's shape is pinned: a tree a build kept is read by every
//! later build only if each shape it was kept in stays known.

use serde_json::Value;
use workspaces::kept::{older_shape, shape};

fn pinned(name: &str) -> Value {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(name);
    let text = std::fs::read_to_string(&file).expect("the pinned shape is there");
    serde_json::from_str(&text).expect("the pinned shape is JSON")
}

#[test]
fn kept_shape_is_pinned() {
    assert!(
        shape() == pinned("kept-2.shape.json"),
        "the kept tree's shape changed, so every tree kept in the old one would never be read: \
         add the shape in kept-2.shape.json to those `kept::read` knows, reading it as it was \
         kept, then pin the new shape as kept-3.shape.json",
    );
}

#[test]
fn the_older_kept_shape_stays_known() {
    assert!(
        older_shape() == pinned("kept-1.shape.json"),
        "`kept::read` no longer knows the shape an older build kept its tree in",
    );
}
