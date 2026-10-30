//! The kept tree's shape is pinned: a tree a build kept is read by every
//! later build only if each shape it was kept in stays known.

use serde_json::Value;
use workspaces::kept::shape;

#[test]
fn kept_shape_is_pinned() {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/kept-1.shape.json");
    let text = std::fs::read_to_string(&file).expect("the pinned shape is there");
    let pinned: Value = serde_json::from_str(&text).expect("the pinned shape is JSON");
    assert!(
        shape() == pinned,
        "the kept tree's shape changed, so every tree kept in the old one would never be read: \
         add the shape in {} to those `kept::read` knows, reading it as it was kept, then pin \
         the new shape as kept-2.shape.json",
        file.display()
    );
}
