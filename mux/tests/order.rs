//! Label order: wherever the user has not arranged a tab, its processes go by
//! their labels, never by their paths.

use std::num::NonZeroU16;

use mux::{Area, Arrangement, Ordered, Split, adopt, layout, settle};
use wire::Path;

fn p(text: &str) -> Path {
    Path::parse(text).expect("a path")
}

fn labelled(nodes: &[(&str, &str)]) -> Ordered {
    Ordered::by_label(nodes.iter().map(|(path, label)| (p(path), *label)))
}

fn paths(nodes: &[&str]) -> Vec<Path> {
    nodes.iter().map(|path| p(path)).collect()
}

fn area(rows: u16, cols: u16) -> Area {
    Area {
        row: 0,
        col: 0,
        rows: NonZeroU16::new(rows).expect("rows"),
        cols: NonZeroU16::new(cols).expect("cols"),
    }
}

#[test]
fn labels_compare_lowercased_then_exactly() {
    let got = labelled(&[
        ("/k1", "gamma"),
        ("/k2", "Beta"),
        ("/k3", "beta"),
        ("/k4", "alpha"),
    ]);
    assert_eq!(got.paths(), paths(&["/k4", "/k2", "/k3", "/k1"]));
}

#[test]
fn a_node_comes_before_those_below_it_and_its_siblings_after_them() {
    let got = labelled(&[
        ("/s/z", "zeta"),
        ("/s", "session"),
        ("/s/a/x", "x"),
        ("/s/a", "alpha"),
        ("/s/m", "mu"),
    ]);
    assert_eq!(
        got.paths(),
        paths(&["/s", "/s/a", "/s/a/x", "/s/m", "/s/z"])
    );
}

#[test]
fn a_path_given_twice_is_kept_once_with_its_first_label() {
    let got = labelled(&[("/a", "zeta"), ("/b", "mu"), ("/a", "alpha")]);
    assert_eq!(got.paths(), paths(&["/b", "/a"]));
}

/// Siblings never share a label, as workspaces refuses one, but the order
/// stays total if they do.
#[test]
fn equal_labels_order_by_id() {
    let got = labelled(&[("/k2", "same"), ("/k1", "same")]);
    assert_eq!(got.paths(), paths(&["/k1", "/k2"]));
}

#[test]
fn the_default_layout_is_in_label_order() {
    // Ids sort one way and labels the other: the labels win, for the groups
    // side by side and for the processes stacked in a group.
    let tops = labelled(&[("/k1", "zeta"), ("/k2", "alpha")]);
    let got = layout(&p("/"), None, None, &tops, area(10, 40));
    let order: Vec<Path> = got.drawn.into_iter().map(|(path, _)| path).collect();
    assert_eq!(order, paths(&["/k2", "/k1"]));

    let session = labelled(&[("/s", "agent"), ("/s/k1", "tests"), ("/s/k2", "shell")]);
    let got = layout(&p("/s"), None, None, &session, area(40, 120));
    let order: Vec<Path> = got.drawn.into_iter().map(|(path, _)| path).collect();
    assert_eq!(order, paths(&["/s", "/s/k2", "/s/k1"]));
}

#[test]
fn adopt_is_in_label_order() {
    let tops = labelled(&[("/k1", "zeta"), ("/k2", "alpha")]);
    let got = adopt(&p("/"), None, &tops);
    let want = Split::Across(vec![
        (NonZeroU16::MIN, Split::Pane(p("/k2"))),
        (NonZeroU16::MIN, Split::Pane(p("/k1"))),
    ]);
    assert_eq!(got.tiled, Some(want));
}

#[test]
fn settle_tiles_the_new_in_label_order() {
    let kept = Arrangement {
        tiled: Some(Split::Pane(p("/k0"))),
        ..Arrangement::default()
    };
    let live = labelled(&[("/k0", "first"), ("/k1", "zeta"), ("/k2", "alpha")]);
    let got = settle(&kept, &p("/"), &live);
    let want = Split::Across(vec![
        (NonZeroU16::MIN, Split::Pane(p("/k0"))),
        (NonZeroU16::MIN, Split::Pane(p("/k2"))),
        (NonZeroU16::MIN, Split::Pane(p("/k1"))),
    ]);
    assert_eq!(got.tiled, Some(want));
}
